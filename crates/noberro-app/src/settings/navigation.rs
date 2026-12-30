//! The sidebar selects an editor. Only the explicit switch button changes who answers.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::tab::TabBar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
  App, Context, Div, FontWeight, Global, InteractiveElement as _, ParentElement as _, SharedString,
  StatefulInteractiveElement as _, StyleRefinement, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use noberro_session::{Config, EditError, PROFILE_TEMPLATES, ProfileId, WRITER_TEMPLATES, WriterId};

use super::ui::{self, Tone};
use super::{AppPage, PAGE_WIDTH, ProfileTab, SECTIONS_WIDTH, SettingsTarget, SettingsView, WriterTab};

const PROFILE_TABS: [(&str, ProfileTab); 6] = [
  ("General", ProfileTab::General),
  ("Instructions", ProfileTab::Instructions),
  ("Buttons", ProfileTab::Buttons),
  ("Voice", ProfileTab::Voice),
  ("Connectors", ProfileTab::Connectors),
  ("External apps", ProfileTab::ExternalApps),
];
const WRITER_TABS: [(&str, WriterTab); 2] = [("Writer", WriterTab::Writer), ("Model", WriterTab::Model)];
const APP_PAGES: [(AppPage, &str, IconName); 6] = [
  (AppPage::General, "General", IconName::Settings),
  (AppPage::Audio, "Audio", IconName::Mic),
  (AppPage::Shortcuts, "Shortcuts", IconName::SquareTerminal),
  (AppPage::ApiKeys, "API keys", IconName::KeyRound),
  (AppPage::Devices, "Devices", IconName::Cpu),
  (AppPage::About, "About", IconName::Info),
];

struct LastSelection(SettingsTarget);
impl Global for LastSelection {}

pub fn last_target(config: &Config, cx: &App) -> SettingsTarget {
  cx.try_global::<LastSelection>()
    .map(|last| &last.0)
    .filter(|target| exists(target, config))
    .cloned()
    .unwrap_or_else(|| initial(config))
}

pub(super) fn sheet_page(target: &SettingsTarget) -> Option<SettingsTarget> {
  match target {
    SettingsTarget::Herdr(id) => Some(connectors_target(id.clone())),
    SettingsTarget::Button { profile, .. } => Some(SettingsTarget::Profile {
      id: profile.clone(),
      tab: ProfileTab::Buttons,
    }),
    _ => None,
  }
}

pub(super) fn remember(target: &SettingsTarget, cx: &mut App) {
  cx.set_global(LastSelection(sheet_page(target).unwrap_or_else(|| target.clone())));
}

pub(super) fn exists(target: &SettingsTarget, config: &Config) -> bool {
  match target {
    SettingsTarget::Profile { id, .. } | SettingsTarget::Herdr(id) => config.profile(id).is_some(),
    SettingsTarget::Button { profile, id } => config
      .profile(profile)
      .is_some_and(|profile| profile.buttons.iter().any(|button| button.id == *id)),
    SettingsTarget::Writer { id, .. } => config.writer(id).is_some(),
    SettingsTarget::ApiKey(_) | SettingsTarget::App(_) => true,
  }
}

pub(super) fn initial(config: &Config) -> SettingsTarget {
  config.active().map_or_else(
    || {
      config
        .writers
        .first()
        .map_or(SettingsTarget::App(AppPage::General), |writer| {
          writer_target(writer.id.clone())
        })
    },
    |profile| profile_target(profile.id.clone()),
  )
}

const fn profile_target(id: ProfileId) -> SettingsTarget {
  SettingsTarget::Profile {
    id,
    tab: ProfileTab::General,
  }
}

const fn writer_target(id: WriterId) -> SettingsTarget {
  SettingsTarget::Writer {
    id,
    tab: WriterTab::Writer,
  }
}

pub(super) fn resolve(config: &Config, requested: SettingsTarget) -> SettingsTarget {
  if let SettingsTarget::Herdr(id) = &requested
    && config.profile(id).is_some_and(|profile| !profile.herdr.enabled)
  {
    return connectors_target(id.clone());
  }
  if exists(&requested, config) {
    requested
  } else {
    initial(config)
  }
}

pub(super) const fn connectors_target(id: ProfileId) -> SettingsTarget {
  SettingsTarget::Profile {
    id,
    tab: ProfileTab::Connectors,
  }
}

pub(super) fn configure_target(profile: &noberro_session::ProfileConfig) -> Option<SettingsTarget> {
  profile.herdr.enabled.then(|| SettingsTarget::Herdr(profile.id.clone()))
}

fn heading(config: &Config, target: &SettingsTarget) -> SharedString {
  let page = match target {
    SettingsTarget::Profile { id, .. } | SettingsTarget::Button { profile: id, .. } | SettingsTarget::Herdr(id) => {
      return config
        .profile(id)
        .map_or("Profile", |profile| &profile.name)
        .to_owned()
        .into();
    }
    SettingsTarget::Writer { id, .. } => {
      return config
        .writer(id)
        .map_or("Writer", |writer| &writer.name)
        .to_owned()
        .into();
    }
    SettingsTarget::ApiKey(_) => AppPage::ApiKeys,
    SettingsTarget::App(page) => *page,
  };
  APP_PAGES
    .iter()
    .find(|(item, _, _)| *item == page)
    .map_or("", |(_, title, _)| *title)
    .into()
}

fn add_button(id: &'static str, label: &'static str) -> Button {
  Button::new(id)
    .ghost()
    .icon(IconName::Plus)
    .accessibility_label(label)
    .tooltip(label)
}

fn item(id: SharedString, name: SharedString, selected: bool, cx: &App) -> SidebarMenuItem {
  // Kit gives hovered rows the selected foreground. Keep the text keyed to the target, independently of hover.
  let foreground = if selected {
    cx.theme().sidebar_accent_foreground
  } else {
    cx.theme().sidebar_foreground
  };
  SidebarMenuItem::new(name.clone())
    .id(id)
    .active(selected)
    .label_style(StyleRefinement::default().text_color(foreground))
    .min_h(px(34.0))
    .max_h(px(34.0))
    // Kit truncates the row label but supplies its tooltip only for a collapsed sidebar.
    .suffix(move |_, _| {
      let name = name.clone();
      div().absolute().inset_0().id("full-name").tooltip(move |window, cx| {
        let name = name.clone();
        Tooltip::element(move |_, _| div().max_w(px(420.0)).child(name.clone())).build(window, cx)
      })
    })
}

impl SettingsView {
  pub(super) fn sidebar(&self, cx: &Context<Self>) -> Sidebar<SidebarGroup<SidebarMenu>> {
    let model = self.model.read(cx);
    let config = model.config();
    let this = cx.weak_entity();
    let profiles = SidebarGroup::new("Assistant profiles").suffix(move |_, _| {
      let this = this.clone();
      add_button("new-profile", "New profile").dropdown_menu(move |menu, _, _| {
        PROFILE_TEMPLATES.into_iter().fold(menu, |menu, (label, template)| {
          let this = this.clone();
          menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = this.update(cx, |view, cx| {
              view.create(|config| config.add_profile(template).map(profile_target), window, cx);
            });
          }))
        })
      })
    });
    let profile_rows = config.profiles.iter().map(|profile| {
      let selected =
        matches!(&self.target, SettingsTarget::Profile { id, .. } | SettingsTarget::Button { profile: id, .. } | SettingsTarget::Herdr(id) if *id == profile.id);
      let active = model.active_profile_id() == Some(&profile.id);
      let id = profile.id.clone();
      let color = crate::window::accent(cx).opacity(if active { 1.0 } else { 0.0 });
      item(
        format!("profile-{id}").into(),
        profile.name.clone().into(),
        selected,
        cx,
      )
      .icon(Icon::new(IconName::Check).size_4().text_color(color))
      .when(active, |row| {
        row.accessibility_label(format!("{}, active", profile.name))
      })
      .on_click(cx.listener(move |view, _, window, cx| view.show(profile_target(id.clone()), window, cx)))
    });
    let profiles = profiles.child(SidebarMenu::new().gap_0p5().pb_3().children(profile_rows));
    let this = cx.weak_entity();
    let writers = SidebarGroup::new("Writers").suffix(move |_, _| {
      let this = this.clone();
      add_button("new-writer", "New writer").dropdown_menu(move |menu, _, _| {
        WRITER_TEMPLATES.into_iter().fold(menu, |menu, (label, template)| {
          let this = this.clone();
          menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = this.update(cx, |view, cx| {
              view.create(|config| config.add_writer(template).map(writer_target), window, cx);
            });
          }))
        })
      })
    });
    let writer_rows = config.writers.iter().map(|writer| {
      let selected = matches!(&self.target, SettingsTarget::Writer { id, .. } if *id == writer.id);
      let id = writer.id.clone();
      item(format!("writer-{id}").into(), writer.name.clone().into(), selected, cx)
        .icon(
          Icon::new(IconName::Pen)
            .size_4()
            .text_color(cx.theme().muted_foreground),
        )
        .on_click(cx.listener(move |view, _, window, cx| view.show(writer_target(id.clone()), window, cx)))
    });
    let writers = writers.child(SidebarMenu::new().gap_0p5().pb_3().children(writer_rows));
    let pages = APP_PAGES.into_iter().map(|(page, title, icon)| {
      let selected = self.app_page_selected(page);
      let color = if selected {
        crate::window::accent(cx)
      } else {
        cx.theme().muted_foreground
      };
      item(title.into(), title.into(), selected, cx)
        .icon(Icon::new(icon).size_4().text_color(color))
        .on_click(cx.listener(move |view, _, window, cx| view.show(SettingsTarget::App(page), window, cx)))
    });
    Sidebar::new("settings-sections")
      .collapsible(false)
      .w(px(SECTIONS_WIDTH))
      .child(profiles)
      .child(writers)
      .child(SidebarGroup::new("App").child(SidebarMenu::new().gap_0p5().children(pages)))
  }

  pub(super) fn app_page_selected(&self, page: AppPage) -> bool {
    self.target == SettingsTarget::App(page)
      || (page == AppPage::ApiKeys && matches!(self.target, SettingsTarget::ApiKey(_)))
  }

  fn create(
    &mut self,
    add: impl FnOnce(&mut Config) -> Result<SettingsTarget, EditError>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if !self.commit_current(Some(window), cx) {
      return;
    }
    let result = self.model.update(cx, |model, cx| model.edit(add, cx));
    self.created(result, window, cx);
  }

  fn created(&mut self, result: Result<SettingsTarget, String>, window: &mut Window, cx: &mut Context<Self>) {
    match result {
      Ok(target) => self.select(target, window, cx),
      Err(reason) => {
        self.error = Some(reason);
        cx.notify();
      }
    }
  }

  fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    match self.target.clone() {
      SettingsTarget::Profile { id, .. } | SettingsTarget::Button { profile: id, .. } | SettingsTarget::Herdr(id) => {
        if !self.commit_current(Some(window), cx) {
          return;
        }
        let result = self.model.update(cx, |model, cx| {
          model.edit_credentials(
            |config, edits| config.duplicate_profile(&id, edits).map(profile_target),
            cx,
          )
        });
        self.created(result, window, cx);
      }
      SettingsTarget::Writer { id, .. } => {
        self.create(|config| config.duplicate_writer(&id).map(writer_target), window, cx);
      }
      _ => {}
    }
  }

  fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !self.commit_current(Some(window), cx) {
      self.confirm_delete = false;
      return;
    }
    let deleted = self.model.update(cx, |model, cx| match &self.target {
      SettingsTarget::Profile { id, .. } | SettingsTarget::Button { profile: id, .. } | SettingsTarget::Herdr(id) => {
        model.edit_credentials(|config, edits| config.delete_profile(id, edits), cx)
      }
      SettingsTarget::Writer { id, .. } => model.edit(|config| config.delete_writer(id), cx),
      _ => Err("Select a profile or writer to delete.".into()),
    });
    match deleted {
      Ok(()) => {
        let target = initial(self.model.read(cx).config());
        self.select(target, window, cx);
      }
      Err(reason) => {
        self.error = Some(reason);
        self.confirm_delete = false;
        cx.notify();
      }
    }
  }

  fn actions(&self, name: &SharedString, cx: &Context<Self>) -> Div {
    let actions = h_flex().flex_none().gap_2().items_center();
    if self.confirm_delete {
      return actions
        .child(ui::button("keep-item", "Keep").on_click(cx.listener(|view, _, _, cx| {
          view.confirm_delete = false;
          cx.notify();
        })))
        .child(
          Button::new("delete-item")
            .label("Delete")
            .danger()
            .on_click(cx.listener(|view, _, window, cx| {
              view.delete(window, cx);
            })),
        );
    }
    let this = cx.weak_entity();
    let overflow = Button::new("item-menu")
      .ghost()
      .icon(IconName::Ellipsis)
      .accessibility_label(format!("More actions for {name}"))
      .tooltip("More actions")
      .dropdown_menu(move |menu, _, _| {
        let duplicate = this.clone();
        let delete = this.clone();
        menu
          .item(PopupMenuItem::new("Duplicate").on_click(move |_, window, cx| {
            let _ = duplicate.update(cx, |view, cx| view.duplicate(window, cx));
          }))
          .item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
            let _ = delete.update(cx, |view, cx| {
              view.confirm_delete = true;
              view.error = None;
              cx.notify();
            });
          }))
      });
    let (SettingsTarget::Profile { id, .. } | SettingsTarget::Button { profile: id, .. } | SettingsTarget::Herdr(id)) =
      &self.target
    else {
      return actions.child(overflow);
    };
    let slot = h_flex().w(px(204.0)).justify_end().items_center();
    let slot = if self.model.read(cx).active_profile_id() == Some(id) {
      slot.child(div().text_sm().text_color(crate::window::accent(cx)).child("Active"))
    } else {
      let id = id.clone();
      let label = SharedString::from(format!("Switch to {name}"));
      slot.child(
        ui::button("switch-profile", label.clone())
          .max_w(px(204.0))
          .tooltip(label)
          .on_click(cx.listener(move |view, _, window, cx| {
            if !view.commit_current(Some(window), cx) {
              return;
            }
            view.error = view.model.update(cx, |model, cx| model.activate(&id, cx)).err();
            cx.notify();
          })),
      )
    };
    actions.child(slot).child(overflow)
  }

  fn tabs(&self, cx: &Context<Self>) -> Option<TabBar> {
    match &self.target {
      SettingsTarget::Profile { id, .. } | SettingsTarget::Button { profile: id, .. } | SettingsTarget::Herdr(id) => {
        let tab = match self.target {
          SettingsTarget::Profile { tab, .. } => tab,
          SettingsTarget::Button { .. } => ProfileTab::Buttons,
          _ => ProfileTab::Connectors,
        };
        let id = id.clone();
        Some(
          tabs(
            &PROFILE_TABS,
            tab,
            move |tab| SettingsTarget::Profile { id: id.clone(), tab },
            cx,
          )
          .small(),
        )
      }
      SettingsTarget::Writer { id, tab } => {
        let id = id.clone();
        Some(tabs(
          &WRITER_TABS,
          *tab,
          move |tab| SettingsTarget::Writer { id: id.clone(), tab },
          cx,
        ))
      }
      _ => None,
    }
  }

  pub(super) fn header(&self, cx: &Context<Self>) -> Div {
    let config = self.model.read(cx).config();
    let name = heading(config, &self.target);
    let tabs = self.tabs(cx);
    let actions = self
      .recovery(cx)
      .or_else(|| tabs.is_some().then(|| self.actions(&name, cx)));
    let status = if self.confirm_delete {
      match self.target {
        SettingsTarget::Profile { .. } | SettingsTarget::Button { .. } | SettingsTarget::Herdr(_) => {
          "Delete this profile and its conversation? This cannot be undone."
        }
        _ => "Delete this writer and its shortcuts? This cannot be undone.",
      }
    } else {
      self.error.as_deref().unwrap_or_default()
    };
    let title = div()
      .id("item-name")
      .flex_1()
      .min_w_0()
      .text_xl()
      .font_weight(FontWeight::SEMIBOLD)
      .truncate()
      .child(name.clone())
      .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx));
    v_flex()
      .flex_none()
      .w_full()
      .max_w(px(PAGE_WIDTH))
      .px_6()
      .pt_4()
      .child(
        h_flex()
          .h(px(36.0))
          .gap_3()
          .items_center()
          .child(title)
          .children(actions),
      )
      .child(ui::status(status.to_owned(), Tone::Bad, cx))
      .children(tabs)
  }
}

fn tabs<T: Copy + Eq + 'static>(
  choices: &'static [(&'static str, T)],
  selected: T,
  target: impl Fn(T) -> SettingsTarget + 'static,
  cx: &Context<SettingsView>,
) -> TabBar {
  let this = cx.weak_entity();
  TabBar::new("editor-tabs")
    .underline()
    .children(choices.iter().map(|(name, _)| *name))
    .selected_index(choices.iter().position(|(_, tab)| *tab == selected).unwrap_or_default())
    .on_click(move |index, window, cx| {
      if let Some((_, tab)) = choices.get(*index) {
        let _ = this.update(cx, |view, cx| view.show(target(*tab), window, cx));
      }
    })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn configure_and_deep_links_follow_herdr_availability() {
    let mut config = Config::default();
    let id = config.active().unwrap().id.clone();
    let target = SettingsTarget::Herdr(id.clone());
    assert_eq!(configure_target(config.active().unwrap()), Some(target.clone()));
    assert_eq!(resolve(&config, target.clone()), target);
    assert_eq!(sheet_page(&target), Some(connectors_target(id.clone())));
    config.profile_mut(&id).unwrap().herdr.enabled = false;
    assert!(configure_target(config.active().unwrap()).is_none());
    assert_eq!(resolve(&config, target), connectors_target(id));
  }

  #[test]
  fn button_links_address_the_edited_profile_even_when_it_is_inactive() {
    let mut config = Config::default();
    let owner = config.add_profile(noberro_session::Preset::Home).unwrap();
    let id = config.add_button(&owner, "Lights", "Check the studio lights.").unwrap();
    let target = SettingsTarget::Button {
      profile: owner.clone(),
      id: id.clone(),
    };
    assert_eq!(resolve(&config, target.clone()), target);
    assert_eq!(
      sheet_page(&target),
      Some(SettingsTarget::Profile {
        id: owner.clone(),
        tab: ProfileTab::Buttons
      })
    );
    assert_ne!(config.active().unwrap().id, owner);
    config.delete_button(&owner, &id).unwrap();
    assert!(!exists(&target, &config));
  }

  #[test]
  fn selecting_an_inactive_assistant_edits_it_without_switching() {
    let mut config = Config::default();
    let active = config.active().unwrap().id.clone();
    let other = config.add_profile(noberro_session::Preset::General).unwrap();
    config.rename_profile(&other, "Studio").unwrap();
    let target = resolve(&config, profile_target(other));
    assert_eq!(heading(&config, &target), "Studio");
    assert_eq!(config.active().unwrap().id, active);
  }

  #[test]
  fn removing_the_last_item_keeps_an_editable_pane_for_each_empty_group() {
    let mut config = Config::default();
    config.writers.clear();
    let id = config.active().unwrap().id.clone();
    let writer = config.add_writer(noberro_session::WriterTemplate::Blank).unwrap();
    let mut assistants_only = config.clone();
    assistants_only.delete_writer(&writer).unwrap();
    assert_eq!(
      resolve(&assistants_only, writer_target(writer.clone())),
      profile_target(id.clone())
    );
    config
      .delete_profile(&id, &mut noberro_session::secrets::CredentialEdits::default())
      .unwrap();
    let target = resolve(&config, profile_target(id));
    assert_eq!(heading(&config, &target), config.writer(&writer).unwrap().name.as_str());
    config.delete_writer(&writer).unwrap();
    let target = resolve(&config, target);
    assert_eq!(target, SettingsTarget::App(AppPage::General));
    assert_eq!(heading(&config, &target), "General");
    assert_eq!(heading(&config, &SettingsTarget::ApiKey("xai".into())), "API keys");
  }
}
