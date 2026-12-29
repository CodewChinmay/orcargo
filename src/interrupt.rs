//! Ctrl-C during a change: the change ends in order and says how things stand, instead of dying without a word.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::signal::unix::{signal, SignalKind};

/// How often Ctrl-C is only taken down. The next one ends the program at once, for a step that never ends.
const PATIENT: u32 = 2;

/// Whether somebody pressed Ctrl-C. The program that a step runs gets the same signal from the terminal.
#[derive(Debug, Clone)]
pub struct Interrupts(Arc<AtomicBool>);

impl Interrupts {
    /// From here on Ctrl-C does not end this program by itself.
    ///
    /// # Errors
    /// When the system does not let the signal be caught; it then ends the program as before.
    pub fn listen() -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()?;
        // Asked for before this returns, so that no signal is missed.
        let mut signals = {
            let _inside = runtime.enter();
            signal(SignalKind::interrupt())?
        };
        let pressed = Arc::new(AtomicBool::new(false));
        let told = Arc::clone(&pressed);
        std::thread::Builder::new()
            .name("ctrl-c".to_owned())
            .spawn(move || {
                runtime.block_on(async {
                    let mut times = 0;
                    while signals.recv().await.is_some() {
                        times += 1;
                        if times > PATIENT {
                            std::process::exit(130);
                        }
                        told.store(true, Ordering::Relaxed);
                        eprintln!("\nStopping. Wait a moment: Orcargo says how things stand.");
                    }
                });
            })?;
        Ok(Self(pressed))
    }

    /// Whether Ctrl-C was pressed since the last time this was asked.
    #[must_use]
    pub fn take(&self) -> bool {
        self.0.swap(false, Ordering::Relaxed)
    }
}
