//! OpenH264 loaded at run time, so that the binary contains no H.264 encoder. Two sources, in order:
//! a system `libopenh264.so.8` (Fedora and openSUSE ship Cisco's build, Debian-based systems their own), then
//! Cisco's official binary, which OPR downloads only when the user asks for it and keeps under the user's data
//! folder. Cisco's binary licence (BINARY_LICENSE.txt) requires that the binary is fetched by the end user's
//! device, that the user can turn it off, and that the notice and the licence text are shown to the user.

use crate::{Error, Result};
use ::openh264::OpenH264API;
use openh264_sys2::API;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    time::Duration,
};

/// Must be shown wherever the user controls the library.
pub const NOTICE: &str = "OpenH264 Video Codec provided by Cisco Systems, Inc.";
/// Cisco's binary licence, to be reproduced where licensing information is shown.
pub const LICENSE: &str = include_str!("BINARY_LICENSE.txt");

const HOST: &str = "ciscobinary.openh264.org";
/// The ABI that the openh264 crate was written for: OpenH264 2.6 and 2.7 share the soname .8.
const SYSTEM_NAME: &str = "libopenh264.so.8";

/// One pinned download: the hashes decide, the server is not trusted. The plain HTTP host is fine for
/// that, and needs no TLS code in the binary.
struct Build {
    /// The decompressed file, which is also the name in the cache.
    file: &'static str,
    bz2_len: usize,
    bz2_sha256: &'static str,
    sha256: &'static str,
}

#[cfg(target_arch = "x86_64")]
const BUILD: Option<Build> = Some(Build {
    file: "libopenh264-2.7.0-linux64.8.so",
    bz2_len: 628_667,
    bz2_sha256: "44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980",
    sha256: "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3",
});
#[cfg(target_arch = "aarch64")]
const BUILD: Option<Build> = Some(Build {
    file: "libopenh264-2.7.0-linux-arm64.8.so",
    bz2_len: 629_040,
    bz2_sha256: "74c7a1d02003d80daf2b4bc7bbb02f73e5548debd4c158b495e1f83d80ebd136",
    sha256: "9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82",
});
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const BUILD: Option<Build> = None;

pub fn applies() -> bool {
    true
}

/// `OPR_DATA_DIR`, else `$XDG_DATA_HOME/opr`, else `~/.local/share/opr`.
fn dir() -> Option<PathBuf> {
    let var = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("OPR_DATA_DIR")
        .or_else(|| var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share"))).map(|d| d.join("opr")))
}

fn off_switch() -> Option<PathBuf> {
    dir().map(|d| d.join("openh264.off"))
}

/// Whether the downloaded library may be used. A system library is not Cisco's binary and is not affected.
pub fn enabled() -> bool {
    off_switch().is_some_and(|p| !p.exists())
}

pub fn set_enabled(on: bool) -> Result<()> {
    let marker = off_switch().ok_or_else(|| Error::Unsupported("no data folder".into()))?;
    if on {
        match std::fs::remove_file(marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    } else {
        std::fs::create_dir_all(marker.parent().unwrap())?;
        Ok(std::fs::write(marker, "")?)
    }
}

fn system() -> Option<OpenH264API> {
    // SAFETY: only the soname that the crate's bindings match is loaded, and its version is checked next.
    let api = unsafe { OpenH264API::from_blob_path_unchecked(SYSTEM_NAME) }.ok()?;
    // SAFETY: a plain function of the loaded library.
    let v = unsafe { api.WelsGetCodecVersion() };
    (v.uMajor == 2 && v.uMinor >= 6).then_some(api)
}

/// A library that is ready to encode, or `NoEncoder` when there is none (or the user turned it off).
pub fn load() -> Result<OpenH264API> {
    if let Some(api) = system() {
        return Ok(api);
    }
    let path = dir().zip(BUILD).map(|(d, b)| d.join(b.file));
    // Tests of the encoder fetch the library themselves, once per machine (needs the network).
    #[cfg(test)]
    if path.as_ref().is_some_and(|p| !p.exists()) {
        download()?;
    }
    let path = path.filter(|p| p.exists());
    match path {
        Some(path) if enabled() => OpenH264API::from_blob_path(path)
            .map_err(|e| Error::platform("Loading OpenH264", format!("{e}; download it again in Settings"))),
        _ => Err(Error::NoEncoder),
    }
}

pub fn ready() -> bool {
    load().is_ok()
}

/// Downloads Cisco's library into the data folder and turns it on. Blocks for a second or two; call it
/// only after the user agreed.
pub fn download() -> Result<()> {
    let build = BUILD.ok_or_else(|| Error::Unsupported("Cisco offers no OpenH264 for this processor".into()))?;
    let dir = dir().ok_or_else(|| Error::Unsupported("no data folder".into()))?;
    let packed = get(HOST, &format!("/{}.bz2", build.file), build.bz2_len)?;
    let library = unpack(&packed, &build)?;
    std::fs::create_dir_all(&dir)?;
    install(&dir.join(build.file), &library)?;
    set_enabled(true)
}

/// Writes next to the target and renames, so that no half-written library can be loaded; a failure
/// (a full disk) removes what was written.
fn install(path: &Path, library: &[u8]) -> std::io::Result<()> {
    let partial = path.with_extension("part");
    let done = std::fs::write(&partial, library).and_then(|()| std::fs::rename(&partial, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    done
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks the download, unpacks it, and checks the result: nothing unpinned is written to disk.
fn unpack(packed: &[u8], build: &Build) -> Result<Vec<u8>> {
    let bad =
        |what: &str| Error::platform("Downloading OpenH264", format!("the {what} is not the file that OPR expects"));
    if hex(packed) != build.bz2_sha256 {
        return Err(bad("download"));
    }
    let mut library = Vec::new();
    // The cap bounds what a damaged archive can expand to.
    bzip2_rs::DecoderReader::new(packed).take(32 << 20).read_to_end(&mut library)?;
    if hex(&library) != build.sha256 {
        return Err(bad("library"));
    }
    Ok(library)
}

/// A minimal HTTP/1.0 GET (the server then neither chunks nor keeps the connection). No redirects, no
/// TLS: the caller checks the body against a pinned hash. `len` is the expected size, and the cap.
fn get(host: &str, path: &str, len: usize) -> Result<Vec<u8>> {
    let fail = |why: String| Error::platform("Downloading OpenH264", why);
    let timeout = Duration::from_secs(20);
    // Network errors are reported as such, not as a video file that could not be written.
    let mut reply = (|| {
        let addr = (host, 80).to_socket_addrs()?.next().ok_or(std::io::ErrorKind::NotFound)?;
        let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        write!(stream, "GET {path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: OPR\r\n\r\n")?;
        let mut reply = Vec::new();
        stream.take(len as u64 + 4096).read_to_end(&mut reply)?;
        Ok(reply)
    })()
    .map_err(|e: std::io::Error| fail(format!("{host}: {e}")))?;
    let end =
        reply.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| fail("no answer from the server".into()))?;
    let head = String::from_utf8_lossy(&reply[..end]);
    let status = head.lines().next().unwrap_or("");
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(fail(format!("the server answered \"{status}\"")));
    }
    let body = reply.split_off(end + 4);
    if body.len() != len {
        return Err(fail(format!("{} bytes arrived, {len} expected", body.len())));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `printf hello | bzip2 -9`
    const HELLO: [u8; 41] = [
        0x42, 0x5a, 0x68, 0x39, 0x31, 0x41, 0x59, 0x26, 0x53, 0x59, 0x19, 0x31, 0x65, 0x3d, 0x00, 0x00, 0x00, 0x81,
        0x00, 0x02, 0x44, 0xa0, 0x00, 0x21, 0x9a, 0x68, 0x33, 0x4d, 0x07, 0x33, 0x8b, 0xb9, 0x22, 0x9c, 0x28, 0x48,
        0x0c, 0x98, 0xb2, 0x9e, 0x80,
    ];
    const BUILD_HELLO: Build = Build {
        file: "hello",
        bz2_len: 41,
        bz2_sha256: "6cb3a1361203961a6fdc7f781eec9f61bfd1fab7cb146462fe0d0eb0a662939f",
        sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
    };

    #[test]
    fn a_download_is_unpacked_only_when_both_hashes_match() {
        assert_eq!(unpack(&HELLO, &BUILD_HELLO).unwrap(), b"hello");
        let mut damaged = HELLO;
        damaged[20] ^= 1;
        assert!(unpack(&damaged, &BUILD_HELLO).is_err());
        // The packed file is right but unpacks to something else than what was pinned.
        let other = Build { sha256: "00", ..BUILD_HELLO };
        assert!(unpack(&HELLO, &other).is_err());
    }

    /// A download that cannot start says so (it is not "the video file could not be written").
    #[test]
    fn an_unreachable_server_is_a_download_error() {
        // `.invalid` never resolves (RFC 6761), online or not.
        let e = get("opr-test.invalid", "/x", 1).unwrap_err();
        assert!(matches!(e, Error::Platform { context: "Downloading OpenH264", .. }), "{e}");
    }

    /// A write or rename that fails (a full disk) must not leave the half-written file behind.
    #[test]
    fn a_failed_install_leaves_no_partial_file() {
        let dir = std::env::temp_dir().join(format!("opr-h264lib-install-{}", std::process::id()));
        // A folder where the library should go makes the rename fail after the write succeeded.
        let path = dir.join("lib");
        std::fs::create_dir_all(&path).unwrap();
        assert!(install(&path, b"x").is_err());
        assert!(!path.with_extension("part").exists());
        let ok = dir.join("ok");
        install(&ok, b"x").unwrap();
        assert_eq!(std::fs::read(&ok).unwrap(), b"x");
        assert!(!ok.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_notice_and_the_licence_are_there() {
        assert!(NOTICE.contains("Cisco Systems, Inc."));
        assert!(LICENSE.contains("OpenH264 Video Codec provided by Cisco Systems, Inc."));
    }

    /// Fetches the real file from Cisco, into a folder of its own, and loads it.
    #[test]
    #[ignore = "needs the network"]
    fn cisco_s_library_downloads_and_loads() {
        let dir = std::env::temp_dir().join(format!("opr-h264lib-{}", std::process::id()));
        // SAFETY: no other test of this crate reads OPR_DATA_DIR, and this one is run alone.
        unsafe { std::env::set_var("OPR_DATA_DIR", &dir) };
        download().unwrap();
        assert!(enabled());
        let path = dir.join(BUILD.unwrap().file);
        OpenH264API::from_blob_path(path).unwrap();
        set_enabled(false).unwrap();
        assert!(!enabled());
        let _ = std::fs::remove_dir_all(dir);
    }
}
