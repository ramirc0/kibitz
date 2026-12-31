//! A higher priority for the threads whose delay a viewer would see or hear, for when other programs keep the
//! processor busy.

/// Lets the thread that calls this go before those of other programs, if the system allows it.
///
/// The system may count how often a user asks and refuse for some seconds, also when another program asks. Threads that
/// live only for a moment MUST NOT call this.
pub fn raise_this_thread() {
    #[cfg(all(target_os = "linux", not(test)))]
    linux::raise_this_thread();
    #[cfg(all(target_os = "macos", not(test)))]
    // SAFETY: This only changes the thread that calls it.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

#[cfg(all(target_os = "linux", not(test)))]
mod linux {
    use std::{process, thread};

    /// As high as for sound. The service allows -15 at most.
    const NICENESS: i32 = -11;

    const SERVICE: &str = "org.freedesktop.RealtimeKit1";

    /// Asks the service that PipeWire asks too, because the system lets no program do this by itself.
    pub fn raise_this_thread() {
        // SAFETY: This only says which thread calls it.
        let id = unsafe { libc::gettid() };
        // The answer can take a while.
        thread::spawn(move || {
            if let Err(error) = zbus::block_on(raise(id)) {
                log::info!("the priority stays as it is: {error}");
            }
        });
    }

    async fn raise(id: i32) -> zbus::Result<()> {
        let system = zbus::Connection::system().await?;
        let service = zbus::Proxy::new(&system, SERVICE, "/org/freedesktop/RealtimeKit1", SERVICE).await?;
        let thread = (u64::from(process::id()), u64::from(id.unsigned_abs()), NICENESS);
        service.call("MakeThreadHighPriorityWithPID", &thread).await
    }
}
