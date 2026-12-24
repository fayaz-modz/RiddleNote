//! Embedded dashboard page (single-file HTML/CSS/JS, no external assets),
//! served at `GET /dashboard`. The page shell is public; every data API
//! behind it requires an admin bearer token (obtained via the password
//! login form or pasted in), kept in browser localStorage.

pub const DASHBOARD_HTML: &str = include_str!("dashboard.html");
