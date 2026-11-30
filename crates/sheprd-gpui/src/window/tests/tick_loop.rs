use super::*;
use crate::connection::ConnectionWake;
use crate::core_terminals::{Host, Purpose};
use std::time::Duration;

/// Starts the window's real scheduler on a fresh wake, maintenance every frame.
fn schedule(
    view: &mut SheprdWindow,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<SheprdWindow>,
) -> ConnectionWake {
    let (wake, events) = ConnectionWake::channel();
    view.connection_wake = wake.clone();
    view.endpoints[0].connection.wake = wake.clone();
    view._poll =
        SheprdWindow::spawn_scheduler(window, cx, events, wake.clone(), Duration::from_millis(16));
    wake
}

/// A tick that comes due while the window is busy, as in a nested run loop,
/// must not end the ticking: results that only a tick takes, such as a
/// started terminal or a close dialog's check, would then wait forever.
#[gpui::test]
fn ticking_resumes_after_a_tick_lands_on_a_busy_window(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            schedule(view, window, cx);
            let purpose = Purpose::Tab {
                focus: false,
                group: None,
                scope: crate::browser::scope(&view.endpoints[0]),
                workspace: "workspace".into(),
            };
            view.core_terminals.start_for_test(
                purpose,
                Host::Local,
                Err(sheprd_core_client::Error::Lost),
            );
        });
    });

    // The timer fires while the window is still being updated.
    cx.update(|_, cx| {
        cx.background_executor()
            .advance_clock(Duration::from_millis(16));
        cx.background_executor().run_until_parked();
    });
    assert!(
        view.read_with(cx, |view, _| view.core_terminals.is_starting()),
        "a busy window cannot tick, so the start still waits"
    );

    // Once the window is free again, the next tick places the start.
    cx.executor().advance_clock(Duration::from_millis(16));
    cx.run_until_parked();
    assert!(
        !view.read_with(cx, |view, _| view.core_terminals.is_starting()),
        "ticking stopped for good after one busy tick"
    );
}

/// A connection wake consumed by a tick the busy window could not take must
/// still be read: the next tick reads the inbox even without a new wake.
#[gpui::test]
fn connection_wake_survives_a_busy_window(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let wake = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.endpoints[0].never_connect();
            schedule(view, window, cx)
        })
    });
    cx.run_until_parked();
    // The first ticks wake the window themselves (focus, activation); let
    // them pass so only the wake below can carry the event.
    for _ in 0..8 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
    }
    view.update(cx, |view, _| {
        view.endpoints[0].connection.inbox.lock().unwrap().apply(
            sheprd_client::ClientEvent::Disconnected {
                reason: "event arrived".into(),
                ssh: None,
            },
        );
    });

    // The wake is taken while the window is still being updated.
    cx.update(|_, cx| {
        wake.notify();
        cx.background_executor().run_until_parked();
    });
    view.read_with(cx, |view, _| {
        assert_ne!(view.live.error.as_deref(), Some("event arrived"))
    });

    // The next tick is maintenance, with no new wake, and still reads it.
    cx.executor().advance_clock(Duration::from_millis(16));
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.live.error.as_deref(), Some("event arrived"))
    });
}
