//! Where the mouse pointer is, in desktop coordinates (the ones window and display positions use), or `None` where
//! the platform cannot say (such as a Wayland session without X).

/// The pointer's position.
#[cfg(target_os = "macos")]
pub fn position() -> Option<(f64, f64)> {
  use objc2_core_graphics::CGEvent;
  // An event made now carries the pointer's location in global display points, top-left origin.
  let event = CGEvent::new(None)?;
  let point = CGEvent::location(Some(&event));
  Some((point.x, point.y))
}

/// The pointer's position.
#[cfg(target_os = "windows")]
#[expect(
  unsafe_code,
  reason = "GetCursorPos only writes the POINT it is given, which lives on this stack"
)]
pub fn position() -> Option<(f64, f64)> {
  use windows::Win32::Foundation::POINT;
  use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
  let mut point = POINT::default();
  // SAFETY: `point` is a valid, writable POINT for the duration of the call.
  unsafe { GetCursorPos(&raw mut point) }.ok()?;
  Some((f64::from(point.x), f64::from(point.y)))
}

/// The pointer's position.
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
pub fn position() -> Option<(f64, f64)> {
  let (connection, screen) = xcb::Connection::connect(None).ok()?;
  let root = connection
    .get_setup()
    .roots()
    .nth(usize::try_from(screen).ok()?)?
    .root();
  let cookie = connection.send_request(&xcb::x::QueryPointer { window: root });
  let reply = connection.wait_for_reply(cookie).ok()?;
  Some((f64::from(reply.root_x()), f64::from(reply.root_y())))
}

/// The pointer's position: unknown on this platform.
#[cfg(not(any(
  target_os = "macos",
  target_os = "windows",
  all(target_os = "linux", not(target_env = "ohos"))
)))]
pub const fn position() -> Option<(f64, f64)> {
  None
}
