use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

use anyhow::Result;

use crate::aerospace::{AerospaceEvent, AerospaceEventStream};

/// Everything that can wake the watch loop. Several threads send into one
/// channel, and only the loop receives.
pub enum Input {
    Event(Result<AerospaceEvent>),
    EventsEnded,
}

#[derive(Debug, PartialEq)]
pub enum Wakeup {
    Burst,
}

pub fn forward_events(events: AerospaceEventStream, inputs: Sender<Input>) {
    thread::spawn(move || {
        for event in events {
            if inputs.send(Input::Event(event)).is_err() {
                return;
            }
        }
        let _ = inputs.send(Input::EventsEnded);
    });
}

/// Yields a burst once no event arrived for `quiet`. Ends when the event
/// stream ends.
pub struct Wakeups {
    receiver: Receiver<Input>,
    quiet: Duration,
    stashed: Option<Input>,
}

impl Wakeups {
    pub fn new(receiver: Receiver<Input>, quiet: Duration) -> Self {
        Self {
            receiver,
            quiet,
            stashed: None,
        }
    }

    fn recv(&mut self, events_pending: bool) -> Option<Input> {
        if let Some(input) = self.stashed.take() {
            return Some(input);
        }
        if !events_pending {
            return Some(self.receiver.recv().unwrap_or(Input::EventsEnded));
        }
        match self.receiver.recv_timeout(self.quiet) {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Input::EventsEnded),
        }
    }
}

impl Iterator for Wakeups {
    type Item = Result<Wakeup>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut events_pending = false;
        loop {
            let Some(input) = self.recv(events_pending) else {
                return Some(Ok(Wakeup::Burst));
            };
            match input {
                Input::Event(Ok(_)) => events_pending = true,
                Input::Event(Err(err)) => return Some(Err(err)),
                Input::EventsEnded => {
                    self.stashed = Some(Input::EventsEnded);
                    return events_pending.then_some(Ok(Wakeup::Burst));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use anyhow::anyhow;

    use super::*;

    struct Paced(Vec<(Duration, Result<AerospaceEvent>)>);

    impl Iterator for Paced {
        type Item = Result<AerospaceEvent>;

        fn next(&mut self) -> Option<Self::Item> {
            if self.0.is_empty() {
                return None;
            }
            let (delay, event) = self.0.remove(0);
            thread::sleep(delay);
            Some(event)
        }
    }

    fn wakeups(events: Vec<(Duration, Result<AerospaceEvent>)>) -> Wakeups {
        let (inputs, receiver) = mpsc::channel();
        forward_events(Box::new(Paced(events)), inputs);
        Wakeups::new(receiver, Duration::from_millis(50))
    }

    const SHORT: Duration = Duration::from_millis(1);
    const LONG: Duration = Duration::from_millis(200);

    #[test]
    fn events_that_arrive_close_together_wake_the_loop_once() {
        let wakeups = wakeups(vec![
            (SHORT, Ok(AerospaceEvent::FocusChanged)),
            (SHORT, Ok(AerospaceEvent::WindowDetected)),
            (LONG, Ok(AerospaceEvent::FocusChanged)),
        ]);

        let wakeups: Vec<_> = wakeups.map(Result::unwrap).collect();

        assert_eq!(wakeups, [Wakeup::Burst, Wakeup::Burst]);
    }

    #[test]
    fn a_failed_event_is_reported() {
        let mut wakeups = wakeups(vec![(SHORT, Err(anyhow!("socket closed")))]);

        assert!(wakeups.next().unwrap().is_err());
    }

    #[test]
    fn wakeups_stay_ended_once_the_event_stream_ended() {
        let mut wakeups = wakeups(vec![]);

        assert!(wakeups.next().is_none());
        assert!(wakeups.next().is_none());
    }
}
