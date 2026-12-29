//! A pretended input method for Wayland, to test writing in Japanese without a keyboard.
//!
//! Whenever a program asks for text, it composes `にほんご` and turns it into `日本語`. It prints when it is wanted
//! and when it is not. Vim keys work beside an input method only if it is not wanted in normal mode.

#[cfg(target_os = "linux")]
mod input_method {
    use std::thread;
    use std::time::Duration;

    use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop, protocol::wl_registry};
    use wayland_protocols_misc::zwp_input_method_v2::client::{
        zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
        zwp_input_method_v2::{Event, ZwpInputMethodV2},
    };

    #[derive(Default)]
    struct State {
        seat: Option<WlSeat>,
        manager: Option<ZwpInputMethodManagerV2>,
        is_wanted: bool,
        /// Whether a program began to want text since the last look.
        is_new: bool,
        serial: u32,
    }

    pub fn run() {
        let connection = Connection::connect_to_env().expect("a compositor");
        let mut events = connection.new_event_queue();
        let queue = events.handle();
        connection.display().get_registry(&queue, ());
        let mut state = State::default();
        events.roundtrip(&mut state).expect("the list of globals");
        let (seat, manager) = (state.seat.take().expect("a seat"), state.manager.take().expect("input methods"));
        let method = manager.get_input_method(&seat, &queue, ());
        println!("ready");
        loop {
            events.blocking_dispatch(&mut state).expect("an event");
            if !std::mem::take(&mut state.is_new) {
                continue;
            }
            for composed in ["に", "にほ", "にほんご"] {
                thread::sleep(Duration::from_millis(300));
                events.roundtrip(&mut state).expect("an answer");
                if !state.is_wanted {
                    break;
                }
                let end = i32::try_from(composed.len()).expect("a short text");
                method.set_preedit_string(composed.to_owned(), end, end);
                method.commit(state.serial);
                connection.flush().expect("a connection");
            }
            thread::sleep(Duration::from_millis(300));
            events.roundtrip(&mut state).expect("an answer");
            if state.is_wanted {
                method.commit_string("日本語".to_owned());
                method.commit(state.serial);
                connection.flush().expect("a connection");
            }
        }
    }

    impl Dispatch<WlRegistry, ()> for State {
        fn event(
            state: &mut Self,
            registry: &WlRegistry,
            event: wl_registry::Event,
            (): &(),
            _: &Connection,
            queue: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global { name, interface, .. } = event else { return };
            if interface == WlSeat::interface().name {
                state.seat = Some(registry.bind(name, 1, queue, ()));
            } else if interface == ZwpInputMethodManagerV2::interface().name {
                state.manager = Some(registry.bind(name, 1, queue, ()));
            }
        }
    }

    impl Dispatch<ZwpInputMethodV2, ()> for State {
        fn event(state: &mut Self, _: &ZwpInputMethodV2, event: Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
            match event {
                Event::Activate => {
                    println!("wanted");
                    (state.is_wanted, state.is_new) = (true, true);
                }
                Event::Deactivate => {
                    println!("not wanted");
                    state.is_wanted = false;
                }
                Event::Done => state.serial += 1,
                Event::Unavailable => println!("another input method is running"),
                _ => {}
            }
        }
    }

    delegate_noop!(State: ignore WlSeat);
    delegate_noop!(State: ZwpInputMethodManagerV2);
}

fn main() {
    #[cfg(target_os = "linux")]
    input_method::run();
}
