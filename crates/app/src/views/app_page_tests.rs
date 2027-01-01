//! The page of an app beside the Activity list.

use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use state::app_page::{AppLink, AppPage};

use crate::app_state::{AppEvent, AppState, Selection};
use crate::layout_guard::frames::{collect, mount};
use crate::views::outlook_view::OUTLOOK_TAG;
use crate::views::shortcuts::{GoBack, OpenActivity, OpenCalendar, OpenOutlook};
use crate::views::shortcuts_tests::bound_action;

const PAGE: &str = "shell/islands/main/app-page";

#[track_caller]
fn open_page(visual: &mut VisualTestContext, app: &Entity<AppState>) {
    visual.dispatch_action(OpenActivity);
    collect(visual, None);
    app.update(visual, |state, cx| {
        let link = "https://teams.microsoft.com/l/entity/app-1/home";
        state.app_page = Some(AppPage {
            id: 1,
            link: AppLink::parse(link).expect("a link to an app"),
            whole_window: false,
            page: None,
        });
        cx.emit(AppEvent::Sidebar);
        cx.notify();
    });
    collect(visual, None);
    assert!(visual.debug_bounds(PAGE).is_some());
    assert!(
        visual.debug_bounds("shell/islands/sidebar").is_some(),
        "the list stays"
    );
}

#[gpui_kit::test]
fn the_page_of_an_app_stands_beside_the_activity_list_until_something_else_opens(
    cx: &mut TestAppContext,
) {
    let (handle, app) = mount(cx);
    let mut visual = VisualTestContext::from_window(handle, cx);
    collect(&mut visual, None);
    let closed = |visual: &mut VisualTestContext| {
        collect(visual, None);
        assert!(visual.debug_bounds(PAGE).is_none());
        assert!(app.read_with(visual, |state, _| state.app_page.is_none()));
    };

    open_page(&mut visual, &app);
    visual.dispatch_action(OpenCalendar);
    closed(&mut visual);

    open_page(&mut visual, &app);
    visual.dispatch_action(GoBack);
    closed(&mut visual);

    open_page(&mut visual, &app);
    app.update(&mut visual, |state, cx| {
        state.select(Selection::Chat("demo-chat-mara".into()), cx);
    });
    closed(&mut visual);

    open_page(&mut visual, &app);
    app.update(&mut visual, |state, cx| {
        let team = state.sidebar.teams[0].team.id.clone();
        state.open_manage_team(&team, cx);
    });
    closed(&mut visual);
    assert!(
        visual
            .debug_bounds("shell/islands/main/manage-team")
            .is_some()
    );
}

#[gpui_kit::test]
fn an_app_from_the_app_bar_takes_the_place_of_the_list_and_the_chat(cx: &mut TestAppContext) {
    let (handle, app) = mount(cx);
    let mut visual = VisualTestContext::from_window(handle, cx);
    collect(&mut visual, None);
    visual.dispatch_action(OpenCalendar);
    collect(&mut visual, None);
    app.update(&mut visual, |state, cx| {
        let link = "https://teams.microsoft.com/l/entity/demo-app-tasks/home";
        state.app_page = Some(AppPage {
            id: 1,
            link: AppLink::parse(link).expect("a link to an app"),
            whole_window: true,
            page: None,
        });
        cx.emit(AppEvent::Sidebar);
        cx.notify();
    });
    collect(&mut visual, None);
    assert!(visual.debug_bounds(PAGE).is_some());
    assert!(visual.debug_bounds("shell/islands/sidebar").is_none());

    let chat = visual.debug_bounds("rail/chat").unwrap();
    visual.simulate_click(chat.center(), Default::default());
    collect(&mut visual, None);
    assert!(visual.debug_bounds(PAGE).is_none());
    assert!(visual.debug_bounds("shell/islands/sidebar").is_some());
}

#[gpui_kit::test]
fn an_app_from_the_app_bar_covers_the_outlook_tab(cx: &mut TestAppContext) {
    let (handle, app) = mount(cx);
    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.dispatch_action(OpenOutlook);
    collect(&mut visual, None);
    assert!(visual.debug_bounds(OUTLOOK_TAG).is_some());
    assert!(app.read_with(&visual, |state, _| state.outlook_in_front()));
    app.update(&mut visual, |state, cx| {
        let link = "https://teams.microsoft.com/l/entity/demo-app-tasks/home";
        state.app_page = Some(AppPage {
            id: 1,
            link: AppLink::parse(link).expect("a link to an app"),
            whole_window: true,
            page: None,
        });
        cx.emit(AppEvent::Sidebar);
        cx.notify();
    });
    collect(&mut visual, None);
    assert!(visual.debug_bounds(PAGE).is_some());
    assert!(visual.debug_bounds(OUTLOOK_TAG).is_none());
    assert!(!app.read_with(&visual, |state, _| state.outlook_in_front()));

    let outlook = visual.debug_bounds("rail/outlook").unwrap();
    visual.simulate_click(outlook.center(), Default::default());
    collect(&mut visual, None);
    assert!(visual.debug_bounds(PAGE).is_none());
    assert!(visual.debug_bounds(OUTLOOK_TAG).is_some());
    assert!(app.read_with(&visual, |state, _| state.outlook_in_front()));
}

/// The places of Teams keep their numbers, and the key of an app opens that app.
#[gpui_kit::test]
fn outlook_in_the_app_bar_takes_no_number_key_from_teams(cx: &mut TestAppContext) {
    let (handle, _) = mount(cx);
    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.update(|window, _| window.activate_window());
    collect(&mut visual, None);
    let mut rail: Vec<_> = [
        "activity",
        "chat",
        "teams",
        "calendar",
        "outlook",
        "calls",
        "agents",
        "demo-app-tasks",
    ]
    .into_iter()
    .filter_map(|key| {
        let tag: &'static str = format!("rail/{key}").leak();
        Some((visual.debug_bounds(tag)?.top(), key))
    })
    .collect();
    rail.sort_by(|one, other| one.0.partial_cmp(&other.0).unwrap());
    let numbered = rail
        .iter()
        .map(|(_, key)| *key)
        .filter(|key| *key != "outlook");
    for (index, key) in numbered.enumerate() {
        let wanted = match key {
            "activity" => "teams::OpenActivity",
            "chat" => "teams::OpenChatsTab",
            "teams" => "teams::OpenChannelsTab",
            "calendar" => "teams::OpenCalendar",
            "calls" => "teams::OpenCallsTab",
            "agents" => "teams::OpenAgents",
            _ => "teams::OpenAppAt",
        };
        let keys = format!("ctrl-{}", index + 1);
        let bound = bound_action(&mut visual, &keys, &["AppShell"]);
        assert_eq!(bound.as_deref(), Some(wanted), "{keys} in {rail:?}");
    }
}

#[gpui_kit::test]
fn more_apps_finds_an_app_and_pins_it(cx: &mut TestAppContext) {
    let (handle, app) = mount(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle, cx);
    collect(&mut visual, None);
    assert!(visual.debug_bounds("rail/demo-app-tasks").is_some());
    let more = visual.debug_bounds("shell/islands/rail/more-apps").unwrap();
    visual.simulate_click(more.center(), Default::default());
    collect(&mut visual, None);
    assert!(visual.debug_bounds("shell/more-apps-panel").is_some());
    assert!(visual.debug_bounds("more-apps/demo-app-rooms").is_some());
    visual.simulate_input("expen");
    collect(&mut visual, None);
    assert!(visual.debug_bounds("more-apps/demo-app-rooms").is_none());
    assert!(visual.debug_bounds("more-apps/demo-app-expenses").is_some());

    app.update(&mut visual, |state, cx| {
        state.pin_app("demo-app-expenses", true, cx)
    });
    collect(&mut visual, None);
    assert!(visual.debug_bounds("more-apps/demo-app-expenses").is_none());
    assert!(visual.debug_bounds("rail/demo-app-expenses").is_some());
}
