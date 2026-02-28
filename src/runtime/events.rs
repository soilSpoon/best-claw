use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    GatewayStarted,
    GatewayStopped,
    PairingApproved { sender_id: String, code: String },
}

type EventHandler = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Default)]
pub struct EventBus {
    handlers: Arc<Mutex<Vec<EventHandler>>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self, handler: EventHandler) {
        self.handlers
            .lock()
            .expect("event handlers lock")
            .push(handler);
    }

    pub fn emit(&self, event: Event) {
        let handlers = self.handlers.lock().expect("event handlers lock").clone();
        for handler in handlers {
            handler(event.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::{Event, EventBus};

    #[test]
    fn subscriber_receives_emitted_event() {
        let bus = EventBus::new();
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&events);
        bus.subscribe(Arc::new(move |event| {
            seen.lock().expect("events lock").push(event);
        }));

        bus.emit(Event::GatewayStarted);

        assert_eq!(
            *events.lock().expect("events lock"),
            vec![Event::GatewayStarted]
        );
    }

    #[test]
    fn multiple_subscribers_receive_event() {
        let bus = EventBus::new();
        let first = Arc::new(Mutex::new(Vec::new()));
        let second = Arc::new(Mutex::new(Vec::new()));

        let first_seen = Arc::clone(&first);
        bus.subscribe(Arc::new(move |event| {
            first_seen.lock().expect("first lock").push(event);
        }));

        let second_seen = Arc::clone(&second);
        bus.subscribe(Arc::new(move |event| {
            second_seen.lock().expect("second lock").push(event);
        }));

        bus.emit(Event::GatewayStopped);

        assert_eq!(
            *first.lock().expect("first lock"),
            vec![Event::GatewayStopped]
        );
        assert_eq!(
            *second.lock().expect("second lock"),
            vec![Event::GatewayStopped]
        );
    }
}
