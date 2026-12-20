//! The pieces every Settings page is built from: a titled group around a card of rows, a row with its title and one
//! line of help or status on the left and its control on the right, and the controls (switch, menu, segmented
//! choice). Sizes follow one scale, so every page reads alike.

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
  StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

/// Height of a status line: one line, reserved whether or not it has text, so a message never moves the rows below.
const STATUS_HEIGHT: f32 = 16.0;
/// Width of a menu's button, so a row's control column lines up with the rows above and below.
pub const MENU_WIDTH: f32 = 220.0;
/// Width of a text field next to its title.
pub const FIELD_WIDTH: f32 = 220.0;

/// How a line of help or status reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
  /// Plain help.
  Muted,
  /// Something worked.
  Good,
  /// Something is wrong or needs doing.
  Bad,
}

fn tone_color(tone: Tone, cx: &App) -> gpui_kit::Hsla {
  match tone {
    Tone::Muted => cx.theme().muted_foreground,
    Tone::Good => cx.theme().success,
    Tone::Bad => cx.theme().danger,
  }
}

/// A group: its title over a card holding `rows`, with a hairline between rows. `note` is one sentence about the
/// whole group, under the card.
pub fn group(title: &str, note: Option<SharedString>, rows: Vec<AnyElement>, cx: &App) -> Div {
  let mut card = v_flex()
    .px_4()
    .rounded(px(10.0))
    .bg(cx.theme().group_box)
    .border_1()
    .border_color(cx.theme().border);
  for (ix, row) in rows.into_iter().enumerate() {
    card = card.child(
      div()
        .when(ix > 0, |row| row.border_t_1().border_color(cx.theme().border))
        .child(row),
    );
  }
  v_flex()
    .gap_2()
    .child(
      div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(SharedString::from(title.to_owned())),
    )
    .child(card)
    .when_some(note, |group, note| {
      group.child(
        div()
          .px_1()
          .text_xs()
          .text_color(cx.theme().muted_foreground)
          .child(note),
      )
    })
}

/// Help under a title: wraps, for text that never changes while the window is open.
pub fn help(text: impl Into<SharedString>, cx: &App) -> Div {
  div()
    .text_xs()
    .text_color(cx.theme().muted_foreground)
    .child(text.into())
}

/// Status under a title: one line of fixed height, cut with an ellipsis, for text that changes.
pub fn status(text: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
  div()
    .h(px(STATUS_HEIGHT))
    .w_full()
    .text_xs()
    .text_color(tone_color(tone, cx))
    .truncate()
    .child(text.into())
}

/// A row: the title with its help or status on the left, the control on the right, vertically centered.
pub fn row(title: impl Into<SharedString>, detail: Option<Div>, control: impl IntoElement) -> AnyElement {
  h_flex()
    .w_full()
    .py_3()
    .gap_4()
    .items_center()
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(div().text_sm().child(title.into()))
        .children(detail),
    )
    .child(h_flex().flex_none().gap_2().items_center().child(control))
    .into_any_element()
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
    .py_3()
    .gap_2()
    .child(
      h_flex()
        .w_full()
        .gap_4()
        .items_center()
        .child(
          v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(div().text_sm().child(title.into()))
            .children(detail),
        )
        .children(aside.map(|aside| h_flex().flex_none().gap_2().child(aside))),
    )
    .child(body)
    .into_any_element()
}

/// A plain line in a card, for an empty list or a note.
pub fn note_row(text: impl Into<SharedString>, cx: &App) -> AnyElement {
  div()
    .py_3()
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

/// A small outlined button.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
  Button::new(id).label(label).outline().small()
}

/// A menu of `options` (value, label) showing the label of `current`, at [`MENU_WIDTH`]; picking one calls `pick`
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

/// A [`menu`] `width` wide, for a row that puts a button beside it within [`MENU_WIDTH`].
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
    .dropdown_caret(true)
    .outline()
    .small()
    .w(px(width))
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
  id: &str,
  choices: &[(&'static str, T)],
  current: T,
  pick: impl Fn(T, &mut App) + Clone + 'static,
  cx: &App,
) -> Div {
  let theme = cx.theme();
  h_flex()
    .flex_none()
    .p(px(3.0))
    .gap_0p5()
    .rounded(px(8.0))
    .bg(theme.secondary)
    .children(choices.iter().map(|&(label, value)| {
      let pick = pick.clone();
      let selected = value == current;
      div()
        .id(SharedString::from(format!("{id}-{label}")))
        .px_3()
        .py_0p5()
        .rounded(px(6.0))
        .text_sm()
        .cursor_pointer()
        .border_1()
        .text_color(if selected {
          theme.foreground
        } else {
          theme.muted_foreground
        })
        .border_color(if selected { theme.border } else { theme.secondary })
        .when(selected, |option| option.bg(theme.background))
        .when(!selected, |option| {
          option.hover(|option| option.text_color(theme.foreground))
        })
        .on_click(move |_, _, cx| pick(value, cx))
        .child(label)
    }))
}
