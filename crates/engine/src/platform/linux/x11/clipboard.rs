//! A file on the X clipboard as a list of URIs, which is what file managers and chat programs
//! paste from. X has no clipboard storage: a thread keeps the selection and answers the programs that ask.

use super::{connect, fail};
use crate::{Error, Result};
use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    thread,
};
use x11rb::{
    atom_manager,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SELECTION_NOTIFY_EVENT,
            SelectionNotifyEvent, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        URI_LIST: b"text/uri-list",
        // GNOME's Files and the GTK programs read this one, KDE and Qt programs the list.
        GNOME_FILES: b"x-special/gnome-copied-files",
    }
}

/// Puts `paths` on the clipboard. The selection lives as long as the application runs or until
/// another program copies something.
pub fn copy_file(paths: &[PathBuf]) -> Result<()> {
    let uris = paths.iter().map(|path| Ok(file_uri(&path.canonicalize()?))).collect::<Result<Vec<_>>>()?;
    let (conn, root) = connect()?;
    let atoms = Atoms::new(&conn).map_err(fail)?.reply().map_err(fail)?;
    let window = conn.generate_id().map_err(fail)?;
    let aux = CreateWindowAux::new();
    conn.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &aux).map_err(fail)?;
    conn.set_selection_owner(window, atoms.CLIPBOARD, x11rb::CURRENT_TIME).map_err(fail)?;
    let owner = conn.get_selection_owner(atoms.CLIPBOARD).map_err(fail)?.reply().map_err(fail)?.owner;
    if owner != window {
        return Err(Error::platform("Copying the file", "another program holds the clipboard"));
    }
    thread::Builder::new().name("opr-clipboard".into()).spawn(move || serve(&conn, &atoms, &uris))?;
    Ok(())
}

/// Answers requests for the selection until another program takes it over.
fn serve(conn: &RustConnection, atoms: &Atoms, uris: &[String]) {
    while let Ok(event) = conn.wait_for_event() {
        match event {
            Event::SelectionClear(_) => return,
            Event::SelectionRequest(r) => {
                // An old client names no property: it wants the answer under the target's name.
                let property = if r.property == x11rb::NONE { r.target } else { r.property };
                let stored = if r.target == atoms.TARGETS {
                    let all = [atoms.TARGETS, atoms.URI_LIST, atoms.GNOME_FILES];
                    Some(conn.change_property32(PropMode::REPLACE, r.requestor, property, AtomEnum::ATOM, &all))
                } else {
                    let body = if r.target == atoms.URI_LIST {
                        Some(uris.iter().map(|uri| format!("{uri}\r\n")).collect::<String>())
                    } else if r.target == atoms.GNOME_FILES {
                        Some(format!("copy\n{}", uris.join("\n")))
                    } else {
                        None
                    };
                    body.map(|b| {
                        conn.change_property8(PropMode::REPLACE, r.requestor, property, r.target, b.as_bytes())
                    })
                };
                let property = if stored.is_some_and(|sent| sent.is_ok()) { property } else { x11rb::NONE };
                let reply = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: r.time,
                    requestor: r.requestor,
                    selection: r.selection,
                    target: r.target,
                    property,
                };
                let _ = conn.send_event(false, r.requestor, EventMask::NO_EVENT, reply);
                let _ = conn.flush();
            }
            _ => {}
        }
    }
}

/// `file://` and the path with everything but unreserved characters and `/` percent-encoded.
fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            uri.push(b.into());
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_become_percent_encoded_uris() {
        assert_eq!(file_uri(Path::new("/home/a b/Clip #1.mp4")), "file:///home/a%20b/Clip%20%231.mp4");
        assert_eq!(file_uri(Path::new("/h\u{e9}")), "file:///h%C3%A9");
    }
}
