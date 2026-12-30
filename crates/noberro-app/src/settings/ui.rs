//! Shared flat rows, one-line status messages and controls for Settings.

use gpui_kit::component::button::{Button, ButtonGroup};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
  StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};

/// More space before a new section than between settings within it.
pub(super) const SECTION_GAP: f32 = 40.0;
/// Height of a status line: one line, reserved whether or not it has text, so a message never moves the rows below.
const STATUS_HEIGHT: f32 = 16.0;
/// Maximum width of a menu in the control column.
pub const MENU_WIDTH: f32 = 220.0;
/// Width of a text field next to its title.
pub const FIELD_WIDTH: f32 = 220.0;
/// The widest a tooltip gets before its text wraps, so a long error stays inside the window.
const TOOLTIP_WIDTH: f32 = 420.0;

/// How a line of help or status reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
  /// Plain help.
  Muted,
  /// Something worked.
  Good,
  /// A setting may need review.
  Warning,
  /// Something is wrong or needs doing.
  Bad,
}

fn tone_color(tone: Tone, cx: &App) -> gpui_kit::Hsla {
  match tone {
    Tone::Muted => cx.theme().muted_foreground,
    Tone::Good => crate::window::accent(cx),
    Tone::Bad => cx.theme().danger,
    Tone::Warning => cx.theme().warning,
  }
}

pub(super) fn section_title(title: impl Into<SharedString>, cx: &App) -> Label {
  Label::new(title)
    .text_xs()
    .font_weight(FontWeight::MEDIUM)
    .text_color(cx.theme().muted_foreground)
}

/// A heading followed by flat rows, with hairlines between them.
pub fn group(title: impl Into<SharedString>, note: Option<SharedString>, rows: Vec<AnyElement>, cx: &App) -> Div {
  let title = title.into();
  let mut group = v_flex()
    .flex_none()
    .w_full()
    .when(!title.is_empty(), |group| group.child(section_title(title, cx)));
  for (ix, row) in rows.into_iter().enumerate() {
    group = group
      .when(ix > 0, |group| group.child(Separator::horizontal()))
      .child(row);
  }
  group.children(note.map(|note| {
    div()
      .pt_2()
      .w(relative(0.58))
      .max_w(px(440.0))
      .text_size(px(11.0))
      .line_height(px(16.0))
      .text_color(cx.theme().muted_foreground)
      .child(note)
  }))
}

/// Keep help on one line at minimum width. Hover to read the full sentence.
pub fn help(text: impl Into<SharedString>, cx: &App) -> Div {
  status(text, Tone::Muted, cx)
}

/// Full text is available even when the control column leaves little room.
pub fn status(text: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
  let text = text.into();
  if text.is_empty() {
    return div().h(px(STATUS_HEIGHT)).w_full();
  }
  let line = div()
    .id(text.clone())
    .w_full()
    .text_xs()
    .text_color(tone_color(tone, cx))
    .truncate()
    .child(text.clone())
    .tooltip(move |window, cx| {
      let text = text.clone();
      Tooltip::element(move |_, _| div().max_w(px(TOOLTIP_WIDTH)).child(text.clone())).build(window, cx)
    });
  div().h(px(STATUS_HEIGHT)).w_full().child(line)
}

/// A row: the title with its help or status on the left, the control on the right, vertically centered.
pub fn row(title: impl Into<SharedString>, detail: Option<Div>, control: impl IntoElement) -> AnyElement {
  row_with_error(title, detail, control, None)
}

/// Errors occupy their own line across both columns. Its height is reserved even when the input is valid.
pub fn row_with_error(
  title: impl Into<SharedString>,
  detail: Option<Div>,
  control: impl IntoElement,
  error: Option<Div>,
) -> AnyElement {
  v_flex()
    .w_full()
    .flex_none()
    .pt_2p5()
    .child(row_header(title, detail, Some(control.into_any_element())).min_h(px(38.0)))
    .child(div().h(px(STATUS_HEIGHT)).w_full().children(error))
    .into_any_element()
}

fn row_header(title: impl Into<SharedString>, detail: Option<Div>, control: Option<AnyElement>) -> Div {
  h_flex()
    .w_full()
    .gap_5()
    .items_center()
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(div().text_sm().truncate().child(title.into()))
        .children(detail),
    )
    .children(control.map(|control| h_flex().flex_none().gap_2().items_center().child(control)))
}

/// A row whose control needs the whole width: the title (and an optional control on its right) above, the detail
/// under it, then `body`.
pub fn block(
  title: impl Into<SharedString>,
  detail: Option<Div>,
  aside: Option<AnyElement>,
  body: impl IntoElement,
) -> AnyElement {
  v_flex()
    .w_full()
    .pt_2p5()
    .pb_4()
    .gap_3()
    .child(row_header(title, detail, aside))
    .child(body)
    .into_any_element()
}

/// A plain line for an empty list or a note.
pub fn note_row(text: impl Into<SharedString>, cx: &App) -> AnyElement {
  div()
    .min_h(px(64.0))
    .flex()
    .items_center()
    .text_sm()
    .text_color(cx.theme().muted_foreground)
    .child(text.into())
    .into_any_element()
}

/// A switch that calls `change` with the new value; `enabled: false` dims it and ignores clicks.
pub fn switch(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  on: bool,
  enabled: bool,
  change: impl Fn(bool, &mut App) + 'static,
) -> Switch {
  Switch::new(id)
    .checked(on)
    .accessibility_label(label)
    .disabled(!enabled)
    .on_click(move |on, _, cx| change(*on, cx))
}

/// An outlined button at the same height as a text field.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
  Button::new(id).label(label).outline()
}

/// A menu of `options` (value, label) showing the label of `current`, capped at [`MENU_WIDTH`]; picking one calls `pick`
/// with the window, for a pick that moves focus.
pub fn menu(
  id: impl Into<ElementId>,
  title: &str,
  options: Vec<(SharedString, SharedString)>,
  current: &str,
  pick: impl Fn(SharedString, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
  sized_menu(MENU_WIDTH, id, title, options, current, pick)
}

/// A [`menu`] with room left for an adjacent control.
pub fn sized_menu(
  width: f32,
  id: impl Into<ElementId>,
  title: &str,
  options: Vec<(SharedString, SharedString)>,
  current: &str,
  pick: impl Fn(SharedString, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
  let shown = options
    .iter()
    .find(|(value, _)| value.as_ref() == current)
    .map_or_else(|| SharedString::from(current.to_owned()), |(_, label)| label.clone());
  let current = SharedString::from(current.to_owned());
  let pick = std::rc::Rc::new(pick);
  let scrollable = options.len() > 8;
  Button::new(id)
    .label(shown.clone())
    .accessibility_label(format!("{title}: {shown}"))
    .tooltip(shown)
    .dropdown_caret(true)
    .outline()
    .max_w(px(width))
    .dropdown_menu(move |menu, _, _| {
      let menu = options.iter().fold(menu, |menu, (value, label)| {
        let pick = pick.clone();
        let value = value.clone();
        menu.item(
          PopupMenuItem::new(label.clone())
            .checked(value == current)
            .on_click(move |_, window, cx| pick(value.clone(), window, cx)),
        )
      });
      menu.scrollable(scrollable)
    })
}

/// A row of short choices, one selected, in one rounded track.
pub fn segmented<T: Copy + PartialEq + 'static>(
  id: impl Into<ElementId>,
  choices: &[(&'static str, T)],
  current: T,
  pick: impl Fn(T, &mut App) + Clone + 'static,
  cx: &App,
) -> ButtonGroup {
  let accent = crate::window::accent(cx);
  ButtonGroup::new(id)
    .flex_none()
    .outline()
    .children(choices.iter().map(|&(label, value)| {
      let pick = pick.clone();
      let selected = value == current;
      Button::new(label)
        .label(label)
        .selected(selected)
        .when(selected, |button| button.bg(accent.opacity(0.12)).text_color(accent))
        .on_click(move |_, _, cx| pick(value, cx))
    }))
}
