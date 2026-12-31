//! TwinTunnel core: per-adapter WireGuard tunnels, the balancer and proxy on top of them, the
//! downloader and whole-PC mode.

pub mod adapters;
pub mod apps;
pub mod api;
pub mod backup;
pub mod bridge;
pub mod diag;
pub mod disk;
pub mod download;
pub mod assoc;
pub mod elevate;
pub mod engine;
pub(crate) mod folder_categories;
pub mod link;
pub mod pin;
pub mod quota;
pub mod rate_limit;
pub mod realtime;
pub mod route_location;
pub mod routing;
pub mod schedule;
// @personal-begin
#[cfg(feature = "search")]
pub mod search;
// @personal-end
pub mod socks;
pub mod speedtest;
pub mod store;
pub mod system;
pub mod warp;
pub mod wg;
pub mod wgconf;

#[cfg(not(target_os = "android"))]
pub mod usenet;
