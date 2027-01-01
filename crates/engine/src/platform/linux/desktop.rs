//! What OPR asks of the desktop over D-Bus, and what happens when that connection is lost: the recording ends and is saved, shortcuts
//! and the request to stay awake come back by themselves, and nothing waits for a desktop that doesn't answer.

use crate::{Error, Result};
use ashpd::{
    desktop::{
        ResponseError, Session,
        global_shortcuts::{GlobalShortcuts, NewShortcut},
        screencast::Screencast,
    },
    zbus::{self, Connection, connection::Builder},
};
use futures_core::Stream;
use std::{
    cell::Cell,
    pin::pin,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    task::{Context, Waker},
    thread,
    time::{Duration, Instant},
};

/// How long the desktop may take to answer a call; its dialogs answer later, with a signal. The same as libdbus.
const ANSWER: Duration = Duration::from_secs(25);
/// How long the end of a recording waits for the desktop to end the sharing.
const GOODBYE: Duration = Duration::from_secs(2);
/// How often to look whether the connection still stands.
const LOOK: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 2000 });
/// The waits before asking for the shortcuts again, once their connection was lost.
const AGAIN: [Duration; 3] = {
    let unit = if cfg!(test) { 50 } else { 1000 };
    [Duration::from_millis(unit), Duration::from_millis(3 * unit), Duration::from_millis(6 * unit)]
};

/// A connection that has carried the shortcuts for this long was a good one: its loss gets all the waits again.
const STEADY: Duration = Duration::from_millis(if cfg!(test) { 1000 } else { 60_000 });

/// A new connection for every use. ashpd would make one for the whole program and never replace it: once that is lost, nothing
/// works until OPR is started again.
pub fn connect() -> zbus::Result<Connection> {
    connect_to(Builder::session()?)
}

fn connect_to(bus: Builder<'_>) -> zbus::Result<Connection> {
    pollster::block_on(bus.method_timeout(ANSWER).build())
}

/// Asks the desktop not to darken the screen and not to sleep, until dropped.
pub struct Awake(#[allow(dead_code)] Sender<()>);

pub fn keep_awake() -> Awake {
    let (held, dropped) = channel::<()>();
    // Its own thread: the desktop may take its time, or never answer.
    thread::spawn(move || stay_awake(connect, &dropped));
    Awake(held)
}

fn stay_awake(connect: impl Fn() -> zbus::Result<Connection>, dropped: &Receiver<()>) {
    let ask = || {
        // Not the portal's Inhibit: GNOME ignores it, without saying so, from a program that was not installed.
        let name = "org.freedesktop.ScreenSaver";
        let bus = connect()?;
        let reason = ("OPR", "Recording the screen");
        pollster::block_on(bus.call_method(
            Some(name),
            "/org/freedesktop/ScreenSaver",
            Some(name),
            "Inhibit",
            &reason,
        ))?;
        zbus::Result::Ok(bus)
    };
    let Ok(mut bus) = ask() else { return }; // a desktop without this service
    while let Err(RecvTimeoutError::Timeout) = dropped.recv_timeout(LOOK) {
        if bus.is_closed() {
            bus = ask().unwrap_or(bus);
        }
    }
    // The request ends with the connection.
}

/// Asks the desktop's GlobalShortcuts portal for `shortcuts`: (id, description, preferred trigger in
/// the XDG notation, such as `CTRL+ALT+r`). The desktop may show a dialog and bind other keys or
/// none. `bound` gets the (id, keys as the desktop describes them) pairs, again after a lost connection was replaced,
/// or why there are no shortcuts (any more); `pressed` runs on a
/// thread of its own with the id of every press, for as long as the program runs. Fails only when
/// that thread cannot start.
/// shortcut: keys changed later in the desktop's settings are not reported back, so the hint shown
/// may go stale until the next start.
pub fn bind_shortcuts(
    shortcuts: Vec<(String, String, Option<String>)>,
    bound: impl Fn(Result<Vec<(String, String)>>) + Send + 'static,
    pressed: impl Fn(&str) + Send + 'static,
) -> Result<()> {
    thread::Builder::new()
        .name("opr-shortcuts".into())
        .spawn(move || serve_shortcuts(connect, &shortcuts, &bound, &pressed))?;
    Ok(())
}

fn serve_shortcuts(
    connect: impl Fn() -> zbus::Result<Connection>,
    shortcuts: &[(String, String, Option<String>)],
    bound: &impl Fn(Result<Vec<(String, String)>>),
    pressed: &impl Fn(&str),
) {
    let (mut worked, mut waits) = (false, AGAIN.iter());
    loop {
        let since = Cell::new(None);
        let up = |keys| {
            since.set(Some(Instant::now()));
            bound(keys);
        };
        let ended = connect()
            .map_err(ashpd::Error::from)
            .and_then(|bus| pollster::block_on(listen(bus, shortcuts, &up, pressed)));
        if since.get().is_some_and(|since| since.elapsed() >= STEADY) {
            waits = AGAIN.iter();
        }
        let why = match ended {
            Ok(()) => {
                worked = true;
                Error::DesktopLost
            }
            Err(e @ ashpd::Error::Response(ResponseError::Cancelled)) => return bound(Err(shortcut_error(e))),
            Err(e) => shortcut_error(e),
        };
        // Only what has worked is asked for again, and not for ever: a desktop may show a dialog each time.
        match waits.next().filter(|_| worked) {
            Some(wait) => thread::sleep(*wait),
            None => return bound(Err(why)),
        }
    }
}

/// Ends without an error when the connection is lost.
async fn listen(
    bus: Connection,
    shortcuts: &[(String, String, Option<String>)],
    bound: &impl Fn(Result<Vec<(String, String)>>),
    pressed: &impl Fn(&str),
) -> ashpd::Result<()> {
    let portal = GlobalShortcuts::with_connection(bus).await?;
    // Subscribed before binding so that no press is lost in between.
    let mut presses = pin!(portal.receive_activated().await?);
    let session = portal.create_session(Default::default()).await?;
    let wanted: Vec<_> = shortcuts
        .iter()
        .map(|(id, what, keys)| NewShortcut::new(id.as_str(), what.as_str()).preferred_trigger(keys.as_deref()))
        .collect();
    let response = portal.bind_shortcuts(&session, &wanted, None, Default::default()).await?.response()?;
    let keys = response.shortcuts().iter().map(|s| (s.id().to_owned(), s.trigger_description().to_owned())).collect();
    bound(Ok(keys));
    while let Some(press) = std::future::poll_fn(|cx| presses.as_mut().poll_next(cx)).await {
        pressed(press.shortcut_id());
    }
    drop(session);
    Ok(())
}

fn shortcut_error(e: ashpd::Error) -> Error {
    match e {
        ashpd::Error::Response(ResponseError::Cancelled) => {
            Error::platform("Asking the desktop for global shortcuts", "the dialog was closed")
        }
        ashpd::Error::PortalNotFound(_) => {
            Error::Unsupported("this desktop offers no global shortcuts to applications".into())
        }
        e => Error::platform("Asking the desktop for global shortcuts", e),
    }
}

/// A screen that the desktop shares with OPR, until this is dropped.
pub struct Sharing {
    bus: Connection,
    done: Option<Sender<()>>,
    over: Receiver<()>,
}

impl Sharing {
    /// `ended` runs when the desktop ends the sharing, or can't be heard any more: then nobody would tell OPR that the user has stopped it.
    pub fn new(bus: Connection, session: Session<Screencast>, ended: impl FnOnce() + Send + 'static) -> Result<Self> {
        let (done, dropped) = channel();
        let (finished, over) = channel();
        let on = bus.clone();
        thread::Builder::new().name("opr-portal".into()).spawn(move || {
            let _finished = finished;
            hold(&on, &session, ended, &dropped);
        })?;
        Ok(Self { bus, done: Some(done), over })
    }

    /// Why the sharing has ended.
    pub fn why(&self) -> Error {
        if self.bus.is_closed() { Error::DesktopLost } else { Error::SourceClosed }
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        drop(self.done.take());
        let _ = self.over.recv_timeout(GOODBYE);
    }
}

/// "Stop sharing" on the desktop only suspends the PipeWire stream, which also happens for other reasons; the session's signal
/// is what tells.
fn hold(bus: &Connection, session: &Session<Screencast>, ended: impl FnOnce(), done: &Receiver<()>) {
    match pollster::block_on(session.receive_closed()) {
        Ok(closed) => {
            let mut closed = pin!(closed);
            while let Err(RecvTimeoutError::Timeout) = done.recv_timeout(Duration::from_millis(100)) {
                if bus.is_closed() || closed.as_mut().poll_next(&mut Context::from_waker(Waker::noop())).is_ready() {
                    return ended();
                }
            }
        }
        Err(_) => ended(),
    }
    // Ends the compositor's "screen is being shared" indicator.
    let _ = pollster::block_on(session.close());
}

#[cfg(test)]
mod tests {
    use super::*;
    use ashpd::zbus::{
        MessageStream,
        message::Type,
        zvariant::{ObjectPath, Value},
    };
    use std::{
        collections::HashMap,
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering::SeqCst},
        },
    };

    type Options<'a> = HashMap<String, Value<'a>>;
    const PORTAL: &str = "org.freedesktop.portal.Desktop";

    /// A desktop of the test's own: a bus, and a program on it that answers like the portal and the screen saver.
    struct Desktop {
        daemon: Child,
        address: String,
        service: Connection,
        /// The names of the calls, in order.
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Desktop {
        fn new() -> Self {
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
                .stdout(Stdio::piped())
                .spawn()
                .expect("dbus-daemon is installed");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
            let address = address.trim().to_owned();
            let service = connect_to(Builder::address(address.as_str()).unwrap()).unwrap();
            let stream = MessageStream::from(&service);
            pollster::block_on(async {
                service.request_name(PORTAL).await.unwrap();
                service.request_name("org.freedesktop.ScreenSaver").await.unwrap();
            });
            let calls = Arc::new(Mutex::new(Vec::new()));
            let desktop = Self { daemon, address, service: service.clone(), calls: calls.clone() };
            thread::spawn(move || pollster::block_on(answer(service, stream, &calls)));
            desktop
        }

        fn connect(&self) -> Connection {
            connect_to(Builder::address(self.address.as_str()).unwrap()).unwrap()
        }

        fn called(&self, name: &str) -> usize {
            self.calls.lock().unwrap().iter().filter(|c| *c == name).count()
        }

        fn share(&self) -> (Sharing, Arc<AtomicBool>, String) {
            let bus = self.connect();
            let ended = Arc::new(AtomicBool::new(false));
            let (asker, (tell, session)) = (bus.clone(), channel());
            thread::spawn(move || {
                tell.send(pollster::block_on(async {
                    Screencast::with_connection(asker).await?.create_session(Default::default()).await
                }))
            });
            let session = session
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|e| panic!("no session, {e}; calls: {:?}", self.calls.lock().unwrap()))
                .unwrap();
            let path = format!("{session:?}").split('"').nth(1).unwrap().to_owned();
            let tell = ended.clone();
            let shared = Sharing::new(bus, session, move || tell.store(true, SeqCst)).unwrap();
            thread::sleep(Duration::from_millis(300)); // it listens now
            assert!(!ended.load(SeqCst), "the sharing goes on");
            (shared, ended, path)
        }
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    async fn answer(service: Connection, mut calls: MessageStream, seen: &Mutex<Vec<String>>) {
        while let Some(Ok(call)) = std::future::poll_fn(|cx| std::pin::Pin::new(&mut calls).poll_next(cx)).await {
            if call.message_type() != Type::MethodCall {
                continue;
            }
            let header = call.header();
            let name = header.member().unwrap().to_string();
            seen.lock().unwrap().push(name.clone());
            let sender = header.sender().unwrap().trim_start_matches(':').replace('.', "_");
            let path = |kind: &str, options: &Options, key: &str| {
                let Some(Value::Str(token)) = options.get(key) else { panic!("{key} in {options:?}") };
                ObjectPath::try_from(format!("/org/freedesktop/portal/desktop/{kind}/{sender}/{token}")).unwrap()
            };
            let body = call.body();
            let mut result = Options::new();
            let request = match name.as_str() {
                "GetAll" => {
                    service.reply(&header, &Options::from([("version".into(), 2u32.into())])).await.unwrap();
                    continue;
                }
                "Get" => {
                    service.reply(&header, &Value::from(2u32)).await.unwrap();
                    continue;
                }
                "Inhibit" => {
                    service.reply(&header, &1u32).await.unwrap();
                    continue;
                }
                "CreateSession" => {
                    let options: Options = body.deserialize().unwrap();
                    result.insert(
                        "session_handle".into(),
                        path("session", &options, "session_handle_token").to_string().into(),
                    );
                    path("request", &options, "handle_token")
                }
                "BindShortcuts" => {
                    let (_, _, _, options): (ObjectPath, Vec<(String, Options)>, String, Options) =
                        body.deserialize().unwrap();
                    let keys = Options::from([
                        ("description".into(), "Record".into()),
                        ("trigger_description".into(), "Ctrl+R".into()),
                    ]);
                    result.insert("shortcuts".into(), vec![("record".to_owned(), keys)].into());
                    path("request", &options, "handle_token")
                }
                _ => continue, // never answered, such as Close
            };
            service.reply(&header, &request).await.unwrap();
            let to = Some(header.sender().unwrap().clone());
            service
                .emit_signal(to, &request, "org.freedesktop.portal.Request", "Response", &(0u32, result))
                .await
                .unwrap();
        }
    }

    fn soon(what: &str, done: impl Fn() -> bool) {
        let begin = Instant::now();
        while !done() {
            assert!(begin.elapsed() < Duration::from_secs(10), "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_lost_connection_ends_the_sharing_and_is_named() {
        let desktop = Desktop::new();
        let (shared, ended, _) = desktop.share();
        drop(desktop);
        soon("the recording hears that the desktop is gone", || ended.load(SeqCst));
        assert!(matches!(shared.why(), Error::DesktopLost), "{}", shared.why());
        let begin = Instant::now();
        drop(shared);
        assert!(begin.elapsed() < GOODBYE, "nobody is left to say goodbye to: {:?}", begin.elapsed());
    }

    #[test]
    fn stop_sharing_on_the_desktop_is_no_lost_connection() {
        let desktop = Desktop::new();
        let (shared, ended, session) = desktop.share();
        let nothing = Options::new();
        pollster::block_on(desktop.service.emit_signal(
            None::<&str>,
            session.as_str(),
            "org.freedesktop.portal.Session",
            "Closed",
            &nothing,
        ))
        .unwrap();
        soon("the recording hears that the user stopped it", || ended.load(SeqCst));
        assert!(matches!(shared.why(), Error::SourceClosed), "{}", shared.why());
    }

    #[test]
    fn stopping_does_not_wait_for_a_desktop_that_never_answers() {
        let desktop = Desktop::new();
        let (shared, ended, _) = desktop.share();
        let begin = Instant::now();
        drop(shared);
        assert!(begin.elapsed() < 2 * GOODBYE, "{:?}", begin.elapsed());
        assert_eq!(desktop.called("Close"), 1, "the desktop was asked to end the sharing");
        assert!(!ended.load(SeqCst));
    }

    /// A desktop restarts now and then for weeks: each one that was there for a while gets all the tries again, one that keeps
    /// dropping at once does not.
    #[test]
    fn shortcuts_come_back_after_every_loss_but_not_for_a_connection_that_keeps_dropping() {
        let mut desktop = Desktop::new();
        let address = Arc::new(Mutex::new(desktop.address.clone()));
        let connect = {
            let address = address.clone();
            move || connect_to(Builder::address(address.lock().unwrap().as_str())?)
        };
        let (tell, told) = channel();
        thread::spawn(move || {
            let wanted = [("record".to_owned(), "Record".to_owned(), None)];
            serve_shortcuts(connect, &wanted, &|keys| _ = tell.send(keys.is_ok()), &|_| ());
        });
        let next = || told.recv_timeout(Duration::from_secs(10)).expect("nothing about the shortcuts");
        let lose = |desktop: &mut Desktop| {
            let new = Desktop::new();
            address.lock().unwrap().clone_from(&new.address);
            *desktop = new;
        };
        assert!(next());
        for loss in 1..=AGAIN.len() + 2 {
            thread::sleep(STEADY + Duration::from_millis(100));
            lose(&mut desktop);
            assert!(next(), "bound again after loss {loss}");
        }
        // The last one stood for no time: from here on the tries run out. One of them brought that one up.
        for _ in 1..AGAIN.len() {
            lose(&mut desktop);
            assert!(next(), "bound again");
        }
        lose(&mut desktop);
        assert!(!next(), "a connection that keeps dropping is given up");
    }

    #[test]
    fn shortcuts_and_staying_awake_survive_a_lost_connection() {
        let (first, second) = (Desktop::new(), Desktop::new());
        let seen = [first.calls.clone(), second.calls.clone()];
        let address = Arc::new(Mutex::new(first.address.clone()));
        let connect = {
            let address = address.clone();
            move || connect_to(Builder::address(address.lock().unwrap().as_str())?)
        };
        let (held, dropped) = channel::<()>();
        let (awake, tell) = (connect.clone(), channel());
        let sleepless = thread::spawn(move || stay_awake(awake, &dropped));
        thread::spawn(move || {
            let wanted = [("record".to_owned(), "Record".to_owned(), None)];
            serve_shortcuts(connect, &wanted, &|keys| drop(tell.0.send(keys)), &|_| ());
        });
        let next = || {
            tell.1
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|e| panic!("nothing about the shortcuts, {e}; calls: {seen:?}"))
        };
        let keys = vec![("record".to_owned(), "Ctrl+R".to_owned())];
        assert_eq!(next().unwrap(), keys);
        soon("asked to stay awake", || first.called("Inhibit") == 1);

        address.lock().unwrap().clone_from(&second.address);
        drop(first);
        assert_eq!(next().unwrap(), keys, "bound again");
        soon("asked again to stay awake", || second.called("Inhibit") == 1);

        drop(second);
        assert!(next().is_err(), "with no desktop left, the user hears that the shortcuts are gone");
        drop(held);
        sleepless.join().unwrap();
    }
}
