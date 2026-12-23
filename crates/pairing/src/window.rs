use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rand_core::{OsRng, RngCore};
use tokio::time::Instant;

pub const CODE_DIGITS: usize = 6;
pub const CODE_LIFETIME: Duration = Duration::from_secs(120);
pub const MAX_ATTEMPTS: u32 = 5;

struct State {
    expires: Instant,
    attempts_left: u32,
    closed: bool,
}

/// One code on the laptop's screen. It works for one pairing, for a limited
/// time and a limited number of tries. Clones share the same limits.
#[derive(Clone)]
pub struct PairingWindow {
    code: Arc<str>,
    state: Arc<Mutex<State>>,
}

impl PairingWindow {
    /// A fresh random code that lasts [`CODE_LIFETIME`].
    pub fn new() -> Self {
        Self::with_lifetime(CODE_LIFETIME)
    }

    pub fn with_lifetime(lifetime: Duration) -> Self {
        Self {
            code: random_code().into(),
            state: Arc::new(Mutex::new(State {
                expires: Instant::now() + lifetime,
                attempts_left: MAX_ATTEMPTS,
                closed: false,
            })),
        }
    }

    /// The digits to show on screen.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// Whether a new attempt would be allowed right now.
    pub fn is_open(&self) -> bool {
        let state = self.lock();
        !state.closed && state.attempts_left > 0 && Instant::now() < state.expires
    }

    pub fn attempts_left(&self) -> u32 {
        self.lock().attempts_left
    }

    pub fn cancel(&self) {
        self.lock().closed = true;
    }

    /// Spends one attempt. Called before anything that depends on the code is
    /// sent, so hanging up early does not give a free guess.
    pub(crate) fn start_attempt(&self) -> bool {
        let mut state = self.lock();
        let open = !state.closed && state.attempts_left > 0 && Instant::now() < state.expires;
        if open {
            state.attempts_left -= 1;
        }
        open
    }

    /// Uses the code up. Only one caller can ever get true.
    pub(crate) fn finish(&self) -> bool {
        let mut state = self.lock();
        let ok = !state.closed && Instant::now() < state.expires;
        state.closed = true;
        ok
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for PairingWindow {
    fn default() -> Self {
        Self::new()
    }
}

fn random_code() -> String {
    let range = 10u32.pow(CODE_DIGITS as u32);
    // Reject the top slice so every code is equally likely.
    let limit = u32::MAX - u32::MAX % range;
    loop {
        let n = OsRng.next_u32();
        if n < limit {
            return format!("{:0width$}", n % range, width = CODE_DIGITS);
        }
    }
}
