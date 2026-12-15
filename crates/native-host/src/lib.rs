//! The program that browsers start to reach the app. It speaks with the extension over
//! standard input and output, and with the app over a named pipe.
//!
//! It is a library, because the executable has to be a part of the app's package: that is
//! how the installer finds it, see `app/src-tauri/src/bin/nexload-native-host.rs`.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use nexload_ipc::{
    Browser, CHROMIUM_EXTENSIONS, FIREFOX_EXTENSIONS, Failure, LARGEST, Reply, Request, frame,
};

mod parent;
mod start;

/// How long the app may take to start, on a slow computer that is busy.
const STARTING: Duration = Duration::from_secs(20);

/// Runs until the browser closes its end. `app` is the program to start when it is needed.
pub fn run(app: &Path) -> io::Result<()> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if !is_our_extension(&arguments) {
        let why = "only the browser extension may start this program";
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    let pipe = nexload_ipc::pipe::name()?;
    let door = Door {
        connect: || nexload_ipc::pipe::connect(&pipe),
        start: || start::app(app),
        browser: parent::browser(),
    };
    serve(&mut io::stdin().lock(), &mut io::stdout().lock(), &door)
}

/// Browsers start only those that our manifest allows, and say who it was: Chrome passes
/// the origin, Firefox the path of the manifest and the ID.
fn is_our_extension(arguments: &[impl AsRef<OsStr>]) -> bool {
    let known = |argument: &OsStr| {
        let chromium = |id: &&str| argument == OsStr::new(&format!("chrome-extension://{id}/"));
        CHROMIUM_EXTENSIONS.iter().any(chromium)
            || FIREFOX_EXTENSIONS.iter().any(|id| argument == *id)
    };
    arguments.iter().any(|argument| known(argument.as_ref()))
}

/// The way to the app.
struct Door<C, S> {
    connect: C,
    start: S,
    /// The browser that has started us, if we know it.
    browser: Option<Browser>,
}

impl<P, C: Fn() -> io::Result<P>, S: Fn() -> io::Result<()>> Door<C, S> {
    /// Connects to the app, after starting it if it does not run and `wake` is set.
    fn open(&self, wake: bool) -> io::Result<P> {
        let missing = |result: &io::Result<P>| {
            let error = result.as_ref().err();
            error.is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
        };
        let mut result = (self.connect)();
        if wake && missing(&result) {
            (self.start)()?;
            let started = Instant::now();
            while missing(&result) && started.elapsed() < STARTING {
                std::thread::sleep(Duration::from_millis(50));
                result = (self.connect)();
            }
        }
        result
    }
}

fn serve<P: Read + Write>(
    input: &mut impl Read,
    output: &mut impl Write,
    door: &Door<impl Fn() -> io::Result<P>, impl Fn() -> io::Result<()>>,
) -> io::Result<()> {
    let mut app = None;
    while let Some(message) = frame::read(input, LARGEST)? {
        let reply = match Request::parse(&message) {
            Ok(mut request) => {
                request.browser = door.browser.unwrap_or(request.browser);
                ask(&request, &mut app, door).unwrap_or_else(|error| {
                    app = None;
                    let reason = match error.kind() {
                        io::ErrorKind::NotFound => Failure::NotRunning,
                        _ => Failure::Internal,
                    };
                    to_json(&Reply::failed(reason, error))
                })
            }
            Err(reply) => to_json(&*reply),
        };
        frame::write(output, &reply)?;
    }
    Ok(())
}

fn ask<P: Read + Write>(
    request: &Request,
    app: &mut Option<P>,
    door: &Door<impl Fn() -> io::Result<P>, impl Fn() -> io::Result<()>>,
) -> io::Result<Vec<u8>> {
    let pipe = match app {
        Some(pipe) => pipe,
        None => app.insert(door.open(request.wake)?),
    };
    // Not the original message: the app gets nothing that was not checked.
    frame::write(pipe, &to_json(request))?;
    let reply = frame::read(pipe, LARGEST)?;
    reply.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the app has ended"))
}

fn to_json(value: &impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("messages have nothing that JSON cannot express")
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::VecDeque;

    use super::*;

    /// Answers every request with the same words.
    #[derive(Default)]
    struct App {
        replies: VecDeque<u8>,
        broken: bool,
    }

    impl Write for App {
        fn write(&mut self, message: &[u8]) -> io::Result<usize> {
            let request = Request::parse(&message[4..]).unwrap();
            assert_eq!(request.browser, Browser::Vivaldi);
            if !self.broken {
                self.replies.extend(frame::pack(b"{\"hello\":1}"));
            }
            Ok(message.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Read for App {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.replies.read(buffer)
        }
    }

    fn talk(
        messages: &[&str],
        connect: impl Fn() -> io::Result<App>,
        start: impl Fn() -> io::Result<()>,
    ) -> Vec<String> {
        let input: Vec<u8> = messages
            .iter()
            .flat_map(|m| frame::pack(m.as_bytes()))
            .collect();
        let mut output = Vec::new();
        let door = Door {
            connect,
            start,
            browser: Some(Browser::Vivaldi),
        };
        serve(&mut input.as_slice(), &mut output, &door).unwrap();
        let mut output = output.as_slice();
        std::iter::from_fn(|| frame::read(&mut output, LARGEST).unwrap())
            .map(|reply| String::from_utf8(reply).unwrap())
            .collect()
    }

    const OPEN: &str = r#"{"version":1,"browser":"chrome","ask":"open"}"#;
    const WAKE: &str = r#"{"version":1,"browser":"chrome","ask":"open","wake":true}"#;

    #[test]
    fn messages_reach_the_app_over_one_connection() {
        let connections = Cell::new(0);
        let connect = || {
            connections.set(connections.get() + 1);
            Ok(App::default())
        };
        let replies = talk(&[OPEN, "nonsense", OPEN], connect, || panic!("it runs"));
        assert_eq!(replies[0], "{\"hello\":1}");
        assert!(replies[1].contains("\"invalid\""), "{}", replies[1]);
        assert_eq!(replies[2], replies[0]);
        assert_eq!(connections.get(), 1);
    }

    #[test]
    fn the_app_is_started_only_on_request() {
        let running = Cell::new(false);
        let connect = || match running.get() {
            true => Ok(App::default()),
            false => Err(io::ErrorKind::NotFound.into()),
        };
        let start = || {
            running.set(true);
            Ok(())
        };
        let replies = talk(&[OPEN, WAKE], connect, start);
        assert!(replies[0].contains("\"notRunning\""), "{}", replies[0]);
        assert_eq!(replies[1], "{\"hello\":1}");
    }

    #[test]
    fn a_lost_app_is_found_again() {
        let connections = Cell::new(0);
        let connect = || {
            connections.set(connections.get() + 1);
            Ok(App {
                broken: connections.get() == 1,
                ..App::default()
            })
        };
        let replies = talk(&[OPEN, OPEN], connect, || Ok(()));
        assert!(replies[0].contains("\"internal\""), "{}", replies[0]);
        assert_eq!(replies[1], "{\"hello\":1}");
    }

    #[test]
    fn strangers_are_recognized() {
        let id = CHROMIUM_EXTENSIONS[0];
        assert!(is_our_extension(&[format!("chrome-extension://{id}/")]));
        assert!(is_our_extension(&["C:\\x.json", FIREFOX_EXTENSIONS[0]]));
        assert!(!is_our_extension(&["chrome-extension://abc/"]));
        assert!(!is_our_extension(&[id]));
        assert!(!is_our_extension(&[""; 0]));
    }
}
