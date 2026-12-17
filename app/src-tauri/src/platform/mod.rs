// Platform abstraction: each OS module exposes the same API surface.
//
//   KeepAwake::start()  -> blocks idle sleep while the value is alive (RAII)
//   setup_done()        -> one-time privileged setup already installed?
//   run_setup()         -> install it (prompts for admin rights ONCE)
//   lid_disable()       -> stop the machine from sleeping when the lid closes
//   lid_restore()       -> restore the user's original lid-close behavior
//   lid_disabled()      -> current system truth (None = cannot determine)
//   power_info()        -> (power source label, battery percent)
//
// macOS additionally exposes lid_closed(), should_sleep_after_restore() and
// sleep_now(), used to put a closed-lid machine to sleep after OFF.
//
// Windows additionally exposes handle_cli(), which serves the elevated
// relaunches of this same executable (see platform::win).

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
