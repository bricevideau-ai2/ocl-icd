//! A small spin lock used for the loader's global state.
//!
//! The loader never calls vendor or layer code while holding this lock, so a
//! simple non-reentrant lock is sufficient.  It is substantially cheaper than
//! `std::sync::RwLock` on the dispatch hot path.

use std::cell::UnsafeCell;
use std::hint::spin_loop;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct SpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: the lock gives exclusive access to the contents, and `T: Send`
// allows the protected value to move between threads.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(value),
        }
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.lock();
        // SAFETY: the lock is held, so there is no concurrent writer.
        let result = f(unsafe { &*self.data.get() });
        self.unlock();
        result
    }

    pub(crate) fn write<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        self.lock();
        // SAFETY: the lock is held, so this thread has exclusive access.
        let result = f(unsafe { &mut *self.data.get() });
        self.unlock();
        result
    }

    fn lock(&self) {
        while self.locked.swap(true, Ordering::Acquire) {
            while self.locked.load(Ordering::Relaxed) {
                spin_loop();
            }
        }
    }

    fn unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }
}
