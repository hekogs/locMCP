#[cfg(windows)]
pub mod activity_hud;
#[cfg(windows)]
pub mod agent;
#[cfg(windows)]
pub mod agent_bridge;
#[cfg(windows)]
mod agent_session;
#[cfg(windows)]
mod agent_trace;
#[cfg(windows)]
mod agent_wait;
#[cfg(windows)]
mod desktop_extras;
#[cfg(windows)]
mod input_pause;
#[cfg(windows)]
mod physical_input;
#[cfg(windows)]
pub use desktop_extras::DesktopPermission;
#[cfg(windows)]
mod agent_feedback;
#[cfg(windows)]
mod agent_sequence;
pub mod audit;
pub mod browser;
#[cfg(windows)]
pub mod browser_session;
#[cfg(windows)]
mod capture;
pub mod desktop;
#[cfg(windows)]
mod desktop_input;
#[cfg(windows)]
mod ocr;
pub mod policy;
pub mod server;
#[cfg(windows)]
mod system_status;
pub mod uia;
#[cfg(windows)]
mod window_control;

#[cfg(windows)]
pub mod terminal;

#[cfg(windows)]
pub mod monitors;

#[cfg(windows)]
mod clipboard;

#[cfg(windows)]
mod owned_app;

#[cfg(windows)]
mod browser_bridge;

#[cfg(windows)]
mod cdp;

#[cfg(windows)]
mod headless_browser;

#[cfg(windows)]
mod browser_profiles;
#[cfg(windows)]
mod terminal_sessions;

#[cfg(windows)]
mod background_agent;
#[cfg(windows)]
mod desktop_manager;
#[cfg(windows)]
mod elevation;
#[cfg(windows)]
mod explorer_target;
#[cfg(windows)]
mod private_desktop;
#[cfg(windows)]
pub mod virtual_desktops;

#[cfg(windows)]
pub mod agent_cursor;

mod skills;
mod work_registry;

mod file_observation;
