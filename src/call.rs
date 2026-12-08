use std::error::Error;
use std::fmt;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::cli::print_json;
use crate::pwa::actions;
use crate::pwa::hub::{Event, Hub};
use crate::pwa::protocol::{BridgeMsg, PhoneMsg, Tone};

pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub struct Reported;

impl fmt::Display for Reported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the request reported a problem")
    }
}

impl Error for Reported {}

pub fn is_reported(err: &io::Error) -> bool {
    err.get_ref().is_some_and(|inner| inner.is::<Reported>())
}

pub fn call(hub: &Arc<Hub>, message: PhoneMsg, timeout: Duration) -> io::Result<Vec<BridgeMsg>> {
    hub.snapshot();
    let (reply, replies) = mpsc::channel();
    let hub = Arc::clone(hub);
    thread::Builder::new().name("octo-call".into()).spawn(move || actions::handle(&hub, message, &reply))?;
    collect(&replies, timeout)
}

fn collect(replies: &Receiver<Event>, timeout: Duration) -> io::Result<Vec<BridgeMsg>> {
    let deadline = Instant::now() + timeout;
    let mut received = Vec::new();
    loop {
        match replies.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Event::Reply(reply)) => received.push(reply),
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(received),
            Err(RecvTimeoutError::Timeout) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("no answer within {timeout:?}")));
            }
        }
    }
}

fn is_problem(reply: &BridgeMsg) -> bool {
    matches!(reply, BridgeMsg::Notice { tone: Tone::Error | Tone::Warn, .. })
}

fn print_replies(replies: &[BridgeMsg]) -> io::Result<()> {
    for reply in replies {
        match reply {
            BridgeMsg::Notice { text, tone: Tone::Error | Tone::Warn } => eprintln!("{text}"),
            BridgeMsg::Notice { text, .. } => println!("{text}"),
            other => print_json(other)?,
        }
    }
    Ok(())
}

pub fn report(replies: &[BridgeMsg], json: bool) -> io::Result<()> {
    if json {
        print_json(&replies)?;
    } else {
        print_replies(replies)?;
    }
    if replies.iter().any(is_problem) { Err(io::Error::other(Reported)) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Home;
    use crate::util::now_ms;

    fn notice(tone: Tone) -> BridgeMsg {
        BridgeMsg::Notice { text: "x".into(), tone }
    }

    fn hub(tag: &str) -> (Arc<Hub>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("octo-call-{tag}-{}-{}", std::process::id(), now_ms()));
        let hub = Hub::open(&Home::at(dir.join("home"))).unwrap();
        (hub, dir)
    }

    #[test]
    fn warnings_and_errors_make_the_command_fail_and_the_rest_does_not() {
        assert!(report(&[notice(Tone::Success), notice(Tone::Info)], true).is_ok());
        assert!(is_reported(&report(&[notice(Tone::Warn)], true).unwrap_err()));
        assert!(is_reported(&report(&[notice(Tone::Success), notice(Tone::Error)], false).unwrap_err()));
        assert!(report(&[], false).is_ok());
    }

    #[test]
    fn other_errors_are_not_mistaken_for_reported_ones() {
        assert!(!is_reported(&io::Error::other("boom")));
        assert!(!is_reported(&io::Error::new(io::ErrorKind::TimedOut, "slow")));
    }

    #[test]
    fn a_request_collects_every_reply_until_the_work_is_done() {
        let (hub, dir) = hub("collects");
        let replies = call(&hub, PhoneMsg::Session { name: "team".into() }, CALL_TIMEOUT).unwrap();
        assert!(matches!(replies.as_slice(), [BridgeMsg::Notice { tone: Tone::Success, .. }]));
        let replies = call(&hub, PhoneMsg::Session { name: "team".into() }, CALL_TIMEOUT).unwrap();
        assert!(matches!(replies.as_slice(), [BridgeMsg::Notice { tone: Tone::Error, .. }]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_request_with_no_reply_returns_an_empty_list() {
        let (hub, dir) = hub("silent");
        assert!(call(&hub, PhoneMsg::Seen { agent: 999 }, CALL_TIMEOUT).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn until_done(replies: &Receiver<Event>) -> Vec<BridgeMsg> {
        let mut seen = Vec::new();
        while let Ok(Event::Reply(reply)) = replies.recv_timeout(Duration::from_secs(10)) {
            let done = matches!(reply, BridgeMsg::Done { .. });
            seen.push(reply);
            if done {
                break;
            }
        }
        seen
    }

    #[test]
    fn a_wrapped_request_answers_and_then_says_it_is_done() {
        let (hub, dir) = hub("wrapped");
        let (reply, replies) = mpsc::channel();
        let wrapped = |id, message| PhoneMsg::Call { id, message: Box::new(message) };
        actions::handle(&hub, wrapped(3, PhoneMsg::Session { name: "team".into() }), &reply);
        let seen = until_done(&replies);
        assert!(matches!(seen.as_slice(), [BridgeMsg::Notice { tone: Tone::Success, .. }, BridgeMsg::Done { id: 3 }]));
        actions::handle(&hub, wrapped(4, PhoneMsg::Seen { agent: 999 }), &reply);
        assert_eq!(until_done(&replies), vec![BridgeMsg::Done { id: 4 }], "a request with no reply still ends");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_request_that_never_finishes_times_out_and_keeps_nothing() {
        let (held, replies) = mpsc::channel();
        held.send(Event::Reply(notice(Tone::Info))).unwrap();
        let err = collect(&replies, Duration::from_millis(50)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert_eq!(err.to_string(), "no answer within 50ms");
        drop(held);
    }

    #[test]
    fn replies_are_collected_in_order_and_other_events_are_ignored() {
        let (sender, replies) = mpsc::channel();
        sender.send(Event::Reply(notice(Tone::Info))).unwrap();
        sender.send(Event::Broadcast(Arc::new(Vec::new()))).unwrap();
        sender.send(Event::Reply(notice(Tone::Success))).unwrap();
        drop(sender);
        let received = collect(&replies, CALL_TIMEOUT).unwrap();
        assert_eq!(received, vec![notice(Tone::Info), notice(Tone::Success)]);
    }
}
