//! A cancel the host answers by polling, for a single-threaded host that no other thread can reach.
//!
//! The [`CancelFlag`](super::CancelFlag) a search reads is a shared `AtomicBool` that another thread sets. A
//! `wasm32-unknown-unknown` module has no other thread in its own memory: the flag a page's other worker sets
//! lives in a `SharedArrayBuffer`, outside it. [`with_external_cancel`] installs a probe for the synchronous call
//! it wraps, and every place that reads the flag also asks the probe ([`external_cancel_tripped`]), so a cancel
//! set from outside is seen at the search's next poll. The probe is scoped to the call and the thread; nothing
//! is kept after it.

use std::cell::RefCell;
use std::rc::Rc;

struct Installed {
    probe: Box<dyn Fn() -> bool>,
    tripped: std::cell::Cell<bool>,
}

thread_local! {
    static EXTERNAL: RefCell<Option<Rc<Installed>>> = const { RefCell::new(None) };
}

/// Restores the previous probe, including when the wrapped call unwinds.
struct Restore(Option<Rc<Installed>>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        EXTERNAL.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// Runs `f` with `probe` installed on this thread. `probe` answers whether the host wants the work stopped; once it
/// answers yes it is not asked again within this scope. Scopes nest and restore their caller.
pub fn with_external_cancel<R>(probe: impl Fn() -> bool + 'static, f: impl FnOnce() -> R) -> R {
    let installed = Rc::new(Installed {
        probe: Box::new(probe),
        tripped: std::cell::Cell::new(false),
    });
    let previous = EXTERNAL.with(|slot| slot.borrow_mut().replace(installed));
    let _restore = Restore(previous);
    f()
}

/// Whether the probe installed on this thread, if any, has answered yes. False outside a scope.
pub fn external_cancel_tripped() -> bool {
    let Some(installed) = EXTERNAL.with(|slot| slot.borrow().clone()) else {
        return false;
    };
    if installed.tripped.get() {
        return true;
    }
    if (installed.probe)() {
        installed.tripped.set(true);
        return true;
    }
    false
}
