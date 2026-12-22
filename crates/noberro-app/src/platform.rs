//! Native calls GPUI and the tray crate do not offer: the panel's click-through area, rounded blur and
//! shadow, the system's Reduce Motion and Reduce Transparency, the menu bar item's name for screen readers,
//! opening at login, the other processes playing audio and the play/pause media key, for pausing media, and
//! opening the app again after it quits, for an update.

use gpui_kit::Window;

#[cfg(target_os = "macos")]
pub use panel::PanelControls;

/// Keep the compact panel click-through except for its top row, which holds its controls and drags it. When Chat
/// expands, accept input over the whole conversation, but never over the invisible space reserved for the shadow.
#[cfg(target_os = "macos")]
mod panel {
  use std::cell::Cell;
  use std::ptr::NonNull;
  use std::rc::Rc;

  use block2::RcBlock;
  use gpui_kit::{Bounds, Pixels, Window};
  use objc2::rc::Retained;
  use objc2::runtime::AnyObject;
  use objc2_app_kit::{NSEvent, NSEventMask, NSWindow};

  #[derive(Clone)]
  pub struct PanelControls(Option<Rc<Tracking>>);

  struct Tracking {
    window: Retained<NSWindow>,
    bounds: Cell<Option<Bounds<Pixels>>>,
    monitors: [Option<Retained<AnyObject>>; 2],
  }

  impl PanelControls {
    #[allow(
      unsafe_code,
      reason = "AppKit's local event monitor must return the original event unchanged"
    )]
    pub fn new(window: &Window) -> Self {
      let Some(window) = super::native_view(window).and_then(objc2_app_kit::NSView::window) else {
        return Self(None);
      };
      window.setIgnoresMouseEvents(true);
      Self(Some(Rc::new_cyclic(|weak: &std::rc::Weak<Tracking>| {
        // A move goes to either Noberro or the app underneath, never both. Monitor only moves, not input.
        let outside = weak.clone();
        let global = RcBlock::new(move |_: NonNull<NSEvent>| {
          if let Some(panel) = outside.upgrade() {
            panel.update();
          }
        });
        let inside = weak.clone();
        let local = RcBlock::new(move |event: NonNull<NSEvent>| {
          if let Some(panel) = inside.upgrade() {
            panel.update();
          }
          event.as_ptr()
        });
        let moves = NSEventMask::MouseMoved;
        Tracking {
          window,
          bounds: Cell::new(None),
          monitors: [
            NSEvent::addGlobalMonitorForEventsMatchingMask_handler(moves, &global),
            // SAFETY: AppKit invokes both handlers on the main thread. The local block returns its input.
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(moves, &local) },
          ],
        }
      })))
    }

    pub fn set_bounds(&self, bounds: Bounds<Pixels>) {
      if let Some(panel) = &self.0
        && panel.bounds.replace(Some(bounds)) != Some(bounds)
      {
        panel.update();
      }
    }
  }

  impl Tracking {
    fn update(&self) {
      let interactive = self.bounds.get().is_some_and(|bounds| {
        let mouse = self.window.mouseLocationOutsideOfEventStream();
        let x = mouse.x - f64::from(bounds.origin.x);
        let y = self.window.frame().size.height - mouse.y - f64::from(bounds.origin.y);
        (0.0..f64::from(bounds.size.width)).contains(&x) && (0.0..f64::from(bounds.size.height)).contains(&y)
      });
      if self.window.ignoresMouseEvents() == interactive {
        self.window.setIgnoresMouseEvents(!interactive);
      }
    }
  }

  impl Drop for Tracking {
    #[allow(
      unsafe_code,
      reason = "AppKit requires a monitor token returned by its registration API"
    )]
    fn drop(&mut self) {
      for monitor in self.monitors.iter().flatten() {
        // SAFETY: each token came directly from AppKit and is removed once on the main thread.
        unsafe { NSEvent::removeMonitor(monitor) };
      }
    }
  }
}

/// The native view behind `window`.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "GPUI exposes the window only as a raw AppKit view pointer")]
fn native_view(window: &Window) -> Option<&objc2_app_kit::NSView> {
  use raw_window_handle::{HasWindowHandle, RawWindowHandle};

  let handle = HasWindowHandle::window_handle(window).ok()?;
  let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
    return None;
  };
  // SAFETY: the AppKit handle points to the live content view. The reference is tied to the GPUI window.
  Some(unsafe { appkit.ns_view.cast::<objc2_app_kit::NSView>().as_ref() })
}

/// Native menu tracking runs a nested event loop. Release GPUI's window and model borrows first.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "muda takes the retained AppKit view as a raw pointer")]
pub fn show_orb_menu(window: &Window, menu: tray_icon::menu::Menu, cx: &gpui_kit::App) {
  use tray_icon::menu::ContextMenu as _;

  let Some(view) = native_view(window).map(objc2::Message::retain) else {
    return;
  };
  cx.spawn(async move |_| {
    if view.window().is_some() {
      // SAFETY: the retained view is still attached and this task runs on the main thread.
      unsafe { menu.show_context_menu_for_nsview(std::ptr::from_ref(&*view).cast(), None) };
    }
  })
  .detach();
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code, reason = "muda takes the tray owner's native window handle")]
pub fn show_orb_menu(icon: tray_icon::TrayIcon, menu: tray_icon::menu::Menu, cx: &gpui_kit::App) {
  use tray_icon::menu::ContextMenu as _;

  cx.spawn(async move |_| {
    let hwnd = icon.window_handle().addr().cast_signed();
    // SAFETY: the task owns a reference to the tray icon for the entire menu loop.
    unsafe { menu.show_context_menu_for_hwnd(hwnd, None) };
  })
  .detach();
}

/// The orb and its detached caption draw their own edges, not a shadow around the window rectangle.
#[cfg(target_os = "macos")]
pub fn floating_overlay(window: &Window, interactive: bool) {
  if let Some(native) = native_view(window).and_then(objc2_app_kit::NSView::window) {
    native.setHasShadow(false);
    native.setIgnoresMouseEvents(!interactive);
  }
}

/// Move the caption with the orb, including across displays. The offset is top-left relative.
#[cfg(target_os = "macos")]
pub fn move_caption(orb: &Window, caption: &Window, offset: gpui_kit::Point<gpui_kit::Pixels>) {
  use objc2_app_kit::NSView;
  use objc2_foundation::NSPoint;

  if let Some(anchor) = native_view(orb).and_then(NSView::window)
    && let Some(popup) = native_view(caption).and_then(NSView::window)
  {
    let frame = anchor.frame();
    popup.setFrameTopLeftPoint(NSPoint::new(
      frame.origin.x + f64::from(offset.x),
      frame.origin.y + frame.size.height - f64::from(offset.y),
    ));
  }
}

/// Move the panel's top left by `offset` from where it is now, down and to the right. `AppKit` reports the move to
/// GPUI at once, so it waits until GPUI's window and model borrows are released. The target is fixed now: of two
/// moves waiting together, the later one wins.
#[cfg(target_os = "macos")]
pub fn move_panel(window: &Window, offset: gpui_kit::Point<gpui_kit::Pixels>, cx: &gpui_kit::App) {
  use objc2_foundation::NSPoint;

  let Some(native) = native_view(window).and_then(objc2_app_kit::NSView::window) else {
    return;
  };
  let frame = native.frame();
  let target = NSPoint::new(
    frame.origin.x + f64::from(offset.x),
    frame.origin.y + frame.size.height - f64::from(offset.y),
  );
  cx.spawn(async move |_| native.setFrameTopLeftPoint(target)).detach();
}

// Elsewhere the popup uses GPUI's initial window bounds and default hit testing.
#[cfg(not(target_os = "macos"))]
pub const fn floating_overlay(_window: &Window, _interactive: bool) {}

#[cfg(not(target_os = "macos"))]
pub const fn move_panel(_window: &Window, _offset: gpui_kit::Point<gpui_kit::Pixels>, _cx: &gpui_kit::App) {}

#[cfg(not(target_os = "macos"))]
pub const fn move_caption(_orb: &Window, _caption: &Window, _offset: gpui_kit::Point<gpui_kit::Pixels>) {}

/// A panel's shape inside its window, in points from the window's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelShape {
  pub x: f32,
  pub y: f32,
  pub width: f32,
  pub height: f32,
  pub radius: f32,
}

/// Fits the blur GPUI puts behind a `Blurred` window to `shape` with continuous corners. Without this the blur fills
/// the whole window rectangle.
#[cfg(target_os = "macos")]
#[allow(
  unsafe_code,
  reason = "the blur view and its layer are reachable only through Objective-C messages"
)]
pub fn shape_panel(window: &Window, shape: PanelShape) {
  use objc2::runtime::{AnyClass, AnyObject, Bool};
  use objc2::{class, msg_send};
  use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

  let Some(view) = native_view(window) else {
    return;
  };
  let Some(native) = view.window() else {
    return;
  };
  let Some(content) = native.contentView() else {
    return;
  };
  let effect: &AnyClass = class!(NSVisualEffectView);
  // SAFETY: every message goes to a live AppKit object on the main thread, with the argument types AppKit declares
  // (`NSUInteger`, `NSRect`, `BOOL`, `CGFloat`, `NSString`); a missing layer is checked before use.
  unsafe {
    let subviews: *mut AnyObject = msg_send![&*content, subviews];
    let count: usize = msg_send![subviews, count];
    let bounds: NSRect = msg_send![&*content, bounds];
    let flipped: Bool = msg_send![&*content, isFlipped];
    let (x, y, width, height) = (
      f64::from(shape.x),
      f64::from(shape.y),
      f64::from(shape.width),
      f64::from(shape.height),
    );
    let origin_y = if flipped.as_bool() {
      y
    } else {
      bounds.size.height - y - height
    };
    for index in 0..count {
      let subview: *mut AnyObject = msg_send![subviews, objectAtIndex: index];
      let is_effect: Bool = msg_send![subview, isKindOfClass: effect];
      if !is_effect.as_bool() {
        continue;
      }
      let frame = NSRect::new(NSPoint::new(x, origin_y), NSSize::new(width, height));
      let _: () = msg_send![subview, setAutoresizingMask: 0_usize];
      let _: () = msg_send![subview, setFrame: frame];
      let _: () = msg_send![subview, setWantsLayer: Bool::YES];
      let layer: *mut AnyObject = msg_send![subview, layer];
      if !layer.is_null() {
        let _: () = msg_send![layer, setCornerRadius: f64::from(shape.radius)];
        let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
        let _: () = msg_send![layer, setCornerCurve: &*NSString::from_str("continuous")];
      }
    }
  }
  // The panel draws its own shadow: the system's would outline the whole, mostly empty, window.
  native.setHasShadow(false);
}

/// Other platforms keep GPUI's own background.
#[cfg(not(target_os = "macos"))]
pub const fn shape_panel(_window: &Window, _shape: PanelShape) {}

/// The system's Reduce Motion and Reduce Transparency settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Accessibility {
  pub reduce_motion: bool,
  pub reduce_transparency: bool,
}

/// Reads [`Accessibility`] from the system.
#[cfg(target_os = "macos")]
#[allow(
  unsafe_code,
  reason = "NSWorkspace's accessibility flags have no binding in the features this crate uses"
)]
pub fn accessibility() -> Accessibility {
  use objc2::runtime::{AnyObject, Bool};
  use objc2::{class, msg_send};

  // SAFETY: class and instance methods without arguments that return `BOOL`, sent on the main thread.
  unsafe {
    let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
    if workspace.is_null() {
      return Accessibility::default();
    }
    let motion: Bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
    let transparency: Bool = msg_send![workspace, accessibilityDisplayShouldReduceTransparency];
    Accessibility {
      reduce_motion: motion.as_bool(),
      reduce_transparency: transparency.as_bool(),
    }
  }
}

/// Other platforms report neither.
#[cfg(not(target_os = "macos"))]
pub const fn accessibility() -> Accessibility {
  Accessibility {
    reduce_motion: false,
    reduce_transparency: false,
  }
}

/// Names the menu bar item for screen readers (the tray crate sets only a tooltip).
#[cfg(target_os = "macos")]
pub fn label_status_item(icon: &tray_icon::TrayIcon, label: &str) {
  use objc2::MainThreadMarker;
  use objc2_app_kit::NSAccessibility as _;
  use objc2_foundation::NSString;

  let Some(mtm) = MainThreadMarker::new() else {
    return;
  };
  if let Some(button) = icon.ns_status_item().and_then(|item| item.button(mtm)) {
    button.setAccessibilityLabel(Some(&NSString::from_str(label)));
  }
}

/// Names the menu bar item. Other platforms use the tooltip.
#[cfg(not(target_os = "macos"))]
pub const fn label_status_item(_icon: &tray_icon::TrayIcon, _label: &str) {}

/// Puts the SF Symbol `symbol` names for an item's id beside that item, in `menu` and its submenus.
#[cfg(target_os = "macos")]
#[allow(
  unsafe_code,
  reason = "muda exposes its menu only as a raw AppKit pointer, and the image visibility has no binding"
)]
pub fn set_menu_symbols(
  menu: &tray_icon::menu::Menu,
  symbol: &dyn Fn(&tray_icon::menu::MenuId) -> Option<&'static str>,
) {
  use objc2::runtime::NSObjectProtocol as _;
  use objc2::{msg_send, sel};
  use objc2_app_kit::{NSImage, NSMenu};
  use objc2_foundation::NSString;
  use tray_icon::menu::{ContextMenu as _, MenuId, MenuItemKind};

  fn apply(native: &NSMenu, items: &[MenuItemKind], symbol: &dyn Fn(&MenuId) -> Option<&'static str>) {
    for (native, item) in native.itemArray().iter().zip(items) {
      if let Some(name) = symbol(item.id()) {
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None);
        native.setImage(image.as_deref());
        // macOS 27 hides menu images unless the item asks for its own; the bindings do not have the property yet.
        if native.respondsToSelector(sel!(setPreferredImageVisibility:)) {
          // SAFETY: the item has this setter, which takes an `NSInteger` enum; 1 is `NSMenuItemImageVisibilityVisible`.
          let () = unsafe { msg_send![&native, setPreferredImageVisibility: 1_isize] };
        }
      }
      if let MenuItemKind::Submenu(submenu) = item
        && let Some(native) = native.submenu()
      {
        apply(&native, &submenu.items(), symbol);
      }
    }
  }

  // SAFETY: the pointer is the live `NSMenu` that `menu` retains for the whole call.
  if let Some(native) = unsafe { menu.ns_menu().cast::<NSMenu>().as_ref() } {
    apply(native, &menu.items(), symbol);
  }
}

/// Only macOS menus take SF Symbols.
#[cfg(not(target_os = "macos"))]
pub const fn set_menu_symbols(
  _menu: &tray_icon::menu::Menu,
  _symbol: &dyn Fn(&tray_icon::menu::MenuId) -> Option<&'static str>,
) {
}

/// Titles `item` with `text` in the system's orange.
#[cfg(target_os = "macos")]
#[allow(
  unsafe_code,
  reason = "AppKit's attribute names are extern statics and their values are untyped"
)]
pub fn set_orange_title(item: &tray_icon::menu::MenuItem, text: &str) {
  use objc2::runtime::AnyObject;
  use objc2_app_kit::{NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName};
  use objc2_foundation::{NSAttributedString, NSDictionary, NSString};

  item.set_text(text);
  let color = NSColor::systemOrangeColor();
  let font = NSFont::menuFontOfSize(0.0);
  // SAFETY: AppKit defines both names, and each is paired with the type it documents: a color and a font.
  let title = unsafe {
    let attributes = NSDictionary::<NSString, AnyObject>::from_slices(
      &[NSForegroundColorAttributeName, NSFontAttributeName],
      &[color.as_ref(), font.as_ref()],
    );
    NSAttributedString::new_with_attributes(&NSString::from_str(text), &attributes)
  };
  item.set_attributed_title(Some(&title));
}

/// Titles `item` with `text`. Only macOS menus color a title.
#[cfg(not(target_os = "macos"))]
pub fn set_orange_title(item: &tray_icon::menu::MenuItem, text: &str) {
  item.set_text(text);
}

/// Whether the app opens at login, as the system has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginItem {
  /// It opens at login.
  #[cfg_attr(
    not(target_os = "macos"),
    expect(
      dead_code,
      reason = "only macOS reads the login item, and other systems never report one on"
    )
  )]
  On,
  /// It does not.
  Off,
  /// It is registered, and the person has to allow it in System Settings.
  NeedsApproval,
  /// This build cannot be a login item (not a bundled app, or another OS).
  Unavailable,
}

/// The app's login item state, read from the system.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "SMAppService has no safe binding")]
pub fn login_item() -> LoginItem {
  use objc2_service_management::{SMAppService, SMAppServiceStatus};

  // SAFETY: class and instance methods without arguments; the service object is retained for the call.
  let status = unsafe { SMAppService::mainAppService().status() };
  match status {
    SMAppServiceStatus::Enabled => LoginItem::On,
    SMAppServiceStatus::RequiresApproval => LoginItem::NeedsApproval,
    SMAppServiceStatus::NotRegistered => LoginItem::Off,
    _ if bundled() => LoginItem::Off,
    _ => LoginItem::Unavailable,
  }
}

/// Registers the app to open at login, or removes it. The error is the system's own text.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "SMAppService has no safe binding")]
pub fn set_login_item(on: bool) -> Result<(), String> {
  use objc2_service_management::SMAppService;

  // SAFETY: as in `login_item`; the methods report failure through the returned error.
  let result = unsafe {
    let service = SMAppService::mainAppService();
    if on {
      service.registerAndReturnError()
    } else {
      service.unregisterAndReturnError()
    }
  };
  result.map_err(|error| error.localizedDescription().to_string())
}

/// Opens the Login Items pane of System Settings.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "SMAppService has no safe binding")]
pub fn open_login_items_settings() {
  // SAFETY: a class method without arguments.
  unsafe { objc2_service_management::SMAppService::openSystemSettingsLoginItems() };
}

/// The process runs from an app bundle, which login items need.
#[cfg(target_os = "macos")]
fn bundled() -> bool {
  std::env::current_exe().is_ok_and(|path| {
    path
      .components()
      .any(|part| part.as_os_str().to_string_lossy().ends_with(".app"))
  })
}

/// Login items are only wired on macOS.
#[cfg(not(target_os = "macos"))]
pub const fn login_item() -> LoginItem {
  LoginItem::Unavailable
}

/// Login items are only wired on macOS.
#[cfg(not(target_os = "macos"))]
pub fn set_login_item(_on: bool) -> Result<(), String> {
  Err("Opening at login is not available on this system.".to_owned())
}

/// Login items are only wired on macOS.
#[cfg(not(target_os = "macos"))]
pub const fn open_login_items_settings() {}

/// Process ids of the other processes sending audio to an output device now: the Core Audio process objects
/// (`kAudioHardwarePropertyProcessObjectList`, macOS 14.2 and later) whose `kAudioProcessPropertyIsRunningOutput` is
/// set, this process left out. `None` when the system cannot say (an older macOS).
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "Core Audio's property calls have no safe binding")]
pub fn other_audio_output() -> Option<Vec<i32>> {
  use std::ptr::{self, NonNull};

  use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectPropertySelector, kAudioHardwarePropertyProcessObjectList, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, kAudioProcessPropertyIsRunningOutput,
    kAudioProcessPropertyPID,
  };

  const fn address(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
      mSelector: selector,
      mScope: kAudioObjectPropertyScopeGlobal,
      mElement: kAudioObjectPropertyElementMain,
    }
  }

  /// Reads a property of `object` that is one `T`.
  fn read<T: Default>(object: AudioObjectID, selector: AudioObjectPropertySelector) -> Option<T> {
    let address = address(selector);
    let mut value = T::default();
    let expected = u32::try_from(size_of::<T>()).ok()?;
    let mut size = expected;
    // SAFETY: the address, the size, and the value are live locals, and `size` holds the value's size in bytes.
    let status = unsafe {
      AudioObjectGetPropertyData(
        object,
        NonNull::from(&address),
        0,
        ptr::null(),
        NonNull::from(&mut size),
        NonNull::from(&mut value).cast(),
      )
    };
    (status == 0 && size == expected).then_some(value)
  }

  let system = AudioObjectID::try_from(kAudioObjectSystemObject).ok()?;
  let list = address(kAudioHardwarePropertyProcessObjectList);
  let mut size = 0_u32;
  // SAFETY: the address and the size are live locals; there is no qualifier.
  let status =
    unsafe { AudioObjectGetPropertyDataSize(system, NonNull::from(&list), 0, ptr::null(), NonNull::from(&mut size)) };
  if status != 0 {
    return None;
  }
  let count = usize::try_from(size).ok()? / size_of::<AudioObjectID>();
  let mut processes: Vec<AudioObjectID> = vec![0; count];
  if count > 0 {
    // SAFETY: `processes` holds `size` bytes, as `size` says; Core Audio writes at most that and sets how much.
    let status = unsafe {
      AudioObjectGetPropertyData(
        system,
        NonNull::from(&list),
        0,
        ptr::null(),
        NonNull::from(&mut size),
        NonNull::new(processes.as_mut_ptr())?.cast(),
      )
    };
    if status != 0 {
      return None;
    }
    processes.truncate(usize::try_from(size).ok()? / size_of::<AudioObjectID>());
  }
  let own = i32::try_from(std::process::id()).ok();
  Some(
    processes
      .into_iter()
      .filter(|&process| read::<u32>(process, kAudioProcessPropertyIsRunningOutput).is_some_and(|on| on != 0))
      .filter_map(|process| read::<i32>(process, kAudioProcessPropertyPID))
      .filter(|&pid| Some(pid) != own)
      .collect(),
  )
}

/// Other platforms cannot tell.
#[cfg(not(target_os = "macos"))]
pub const fn other_audio_output() -> Option<Vec<i32>> {
  None
}

/// Presses and releases the system's play/pause media key, which the system hands to the app that last played media,
/// as the keyboard's key does. Posting events needs the Accessibility permission (`CGPreflightPostEventAccess`);
/// without it nothing is sent and this returns `false`.
#[cfg(target_os = "macos")]
pub fn press_play_pause() -> bool {
  use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
  use objc2_core_graphics::{CGEvent, CGEventTapLocation, CGPreflightPostEventAccess};
  use objc2_foundation::NSPoint;

  /// `NX_KEYTYPE_PLAY` in `IOKit/hidsystem/ev_keymap.h`.
  const KEY_PLAY: isize = 16;
  /// `NX_SUBTYPE_AUX_CONTROL_BUTTONS`: a system-defined event that carries a media key.
  const AUX_CONTROL_BUTTONS: i16 = 8;
  /// `NX_KEYDOWN` and `NX_KEYUP`, the key's state in the event's data.
  const DOWN: isize = 0xa;
  const UP: isize = 0xb;

  if !CGPreflightPostEventAccess() {
    return false;
  }
  for state in [DOWN, UP] {
    let flags = NSEventModifierFlags::from_bits_retain(state.unsigned_abs() << 8);
    let Some(event) =
      NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::SystemDefined,
        NSPoint::new(0.0, 0.0),
        flags,
        0.0,
        0,
        None,
        AUX_CONTROL_BUTTONS,
        (KEY_PLAY << 16) | (state << 8),
        -1,
      )
    else {
      return false;
    };
    let Some(event) = event.CGEvent() else {
      return false;
    };
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
  }
  true
}

/// Media keys are only wired on macOS.
#[cfg(not(target_os = "macos"))]
pub const fn press_play_pause() -> bool {
  false
}

/// Asks the system for the permission [`press_play_pause`] needs; macOS shows its prompt pointing to Accessibility
/// in System Settings when it is not granted yet.
#[cfg(target_os = "macos")]
pub fn request_media_key_access() {
  if !objc2_core_graphics::CGRequestPostEventAccess() {
    tracing::info!("pausing media waits for the Accessibility permission");
  }
}

/// Media keys are only wired on macOS.
#[cfg(not(target_os = "macos"))]
pub const fn request_media_key_access() {}

/// Opens this app's bundle again once this process has exited, so a restart picks up the update installed over it.
/// The caller quits right after.
#[cfg(target_os = "macos")]
pub fn relaunch() -> std::io::Result<()> {
  let exe = std::env::current_exe()?;
  // …/Noberro.app/Contents/MacOS/noberro-app
  let bundle = exe
    .ancestors()
    .nth(3)
    .filter(|path| path.extension().is_some_and(|extension| extension == "app"))
    .ok_or_else(|| std::io::Error::other("not running from an app bundle"))?;
  std::process::Command::new("/bin/sh")
    .arg("-c")
    .arg(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; open "$2""#)
    .arg("sh")
    .arg(std::process::id().to_string())
    .arg(bundle)
    .spawn()
    .map(drop)
}

/// Only macOS updates itself.
#[cfg(not(target_os = "macos"))]
pub fn relaunch() -> std::io::Result<()> {
  Err(std::io::Error::other(
    "restarting to update is not available on this system",
  ))
}

/// Whether this system can pause other apps' media during a conversation.
pub const MEDIA_PAUSE_AVAILABLE: bool = cfg!(target_os = "macos");

/// Asks with the system's own alert: `message` in bold, `detail` under it, a destructive `confirm` button and a
/// `cancel` button. Escape cancels and Return does nothing, so a reflex key press never confirms. Blocks until
/// answered; call it outside any GPUI update, since GPUI work queued meanwhile waits for the answer. `true` when
/// confirmed.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "NSAlert has no binding in the features this crate uses")]
pub fn confirm(message: &str, detail: &str, confirm: &str, cancel: &str) -> bool {
  use objc2::rc::Retained;
  use objc2::runtime::{AnyObject, Bool};
  use objc2::{class, msg_send};
  use objc2_foundation::NSString;

  /// `NSAlertFirstButtonReturn`: the first button added, `confirm`.
  const FIRST_BUTTON: isize = 1000;
  /// `NSAlertStyleWarning`.
  const WARNING: usize = 0;

  // SAFETY: messages to a new NSAlert, its buttons, and the shared application on the main thread, with the argument
  // and return types AppKit declares (`NSString *`, `NSButton *`, `BOOL`, `NSUInteger`, `NSModalResponse`).
  unsafe {
    let alert: Option<Retained<AnyObject>> = msg_send![class!(NSAlert), new];
    let Some(alert) = alert else {
      return false;
    };
    let _: () = msg_send![&*alert, setAlertStyle: WARNING];
    let _: () = msg_send![&*alert, setMessageText: &*NSString::from_str(message)];
    let _: () = msg_send![&*alert, setInformativeText: &*NSString::from_str(detail)];
    let yes: *mut AnyObject = msg_send![&*alert, addButtonWithTitle: &*NSString::from_str(confirm)];
    // A button titled Cancel takes Escape on its own.
    let _: *mut AnyObject = msg_send![&*alert, addButtonWithTitle: &*NSString::from_str(cancel)];
    if !yes.is_null() {
      // The first button takes Return by default: a destructive one must not.
      let _: () = msg_send![yes, setHasDestructiveAction: Bool::YES];
      let _: () = msg_send![yes, setKeyEquivalent: &*NSString::from_str("")];
    }
    // A menu bar app is not active on its own: without this the alert opens behind other apps' windows.
    let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
    if !app.is_null() {
      let _: () = msg_send![app, activateIgnoringOtherApps: Bool::YES];
    }
    let response: isize = msg_send![&*alert, runModal];
    response == FIRST_BUTTON
  }
}

/// Other platforms have no alert wired yet: nothing is confirmed, so nothing destructive happens.
#[cfg(not(target_os = "macos"))]
pub fn confirm(message: &str, _detail: &str, _confirm: &str, _cancel: &str) -> bool {
  tracing::warn!(message, "no confirmation dialog on this system; nothing was done");
  false
}

/// Sets this process's PATH, which every program it starts inherits.
///
/// Call it only as the first thing in `main`, while no other thread reads the environment.
#[cfg(unix)]
#[allow(
  unsafe_code,
  clippy::disallowed_methods,
  reason = "the one environment change, made at the top of main before any thread that reads it exists; re-executing \
            with the PATH instead costs the menu bar item on macOS"
)]
pub fn set_path(path: &std::ffi::OsStr) {
  // SAFETY: `main` calls this before the runtime, logging, and the UI start. The only other thread there can be is
  // the one that read the shell's output, which touches nothing but its pipe.
  unsafe { std::env::set_var("PATH", path) };
}
