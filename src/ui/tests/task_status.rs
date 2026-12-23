use eframe::egui::{Context as UiContext, Key, Modifiers};

use super::support::{
    TASK_CELL, card_text, click, click_at, escape, frame, one_saved_task, press, text_position,
    typed, wait_for,
};
use crate::app_data::AppData;
use crate::ui::App;
use crate::ui::install_icon_font;
use crate::ui::map::Status;

fn shown_status(app: &App, id: &str) -> Option<Status> {
    app.map
        .world
        .tasks
        .iter()
        .find(|task| task.id.as_deref() == Some(id))
        .map(|task| task.activity.kind)
}

fn wait_for_status(ctx: &UiContext, app: &mut App, id: &str, status: Status) {
    wait_for(ctx, app, &format!("{status:?} after the reply"), |app| {
        shown_status(app, id) == Some(status) && !app.task_menu.command_pending()
    });
}

fn saved_status(app_data: &AppData, id: &str) -> Option<String> {
    rusqlite::Connection::open(app_data.root.join("menda.db"))
        .expect("read store")
        .query_row("SELECT manual_status FROM tasks WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .expect("saved status")
}

#[test]
fn the_overview_status_list_sets_and_clears_a_manual_status() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);

    click(&ctx, &mut app, "Automatic");
    click(&ctx, &mut app, "Completed");
    wait_for_status(&ctx, &mut app, &id, Status::Completed);
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("completed"));
    assert_eq!(app.map.selected, Some(TASK_CELL), "the task stays selected");

    click(&ctx, &mut app, "Completed");
    click(&ctx, &mut app, "Automatic");
    wait_for_status(&ctx, &mut app, &id, Status::Idle);
    assert_eq!(saved_status(&app_data, &id), None);

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn s_opens_the_status_list_and_the_arrows_jk_and_enter_choose_a_status() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);
    let choose = |app: &mut App, keys: &[Key]| {
        frame(&ctx, app, typed("s"));
        frame(&ctx, app, Vec::new());
        assert!(card_text(&ctx, app, "Failed"), "s opens the list");
        for &key in keys {
            press(&ctx, app, key, Modifiers::NONE);
        }
        press(&ctx, app, Key::Enter, Modifiers::NONE);
    };

    choose(&mut app, &[Key::ArrowDown, Key::J, Key::ArrowDown, Key::J]);
    wait_for_status(&ctx, &mut app, &id, Status::Blocked);
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("blocked"));
    assert_eq!(
        app.map.selected,
        Some(TASK_CELL),
        "the arrows and jk do not move the map"
    );

    choose(
        &mut app,
        &[Key::ArrowUp, Key::K, Key::ArrowUp, Key::K, Key::K],
    );
    wait_for_status(&ctx, &mut app, &id, Status::Idle);
    assert_eq!(saved_status(&app_data, &id), None);

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn escape_closes_an_open_status_list_before_the_menu() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (_app_data, daemon, mut app, _id) = one_saved_task(&directory, &ctx);

    click(&ctx, &mut app, "Automatic");
    assert!(card_text(&ctx, &mut app, "Blocked"), "the list opens");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(
        !card_text(&ctx, &mut app, "Blocked"),
        "Escape closes the list"
    );
    assert_eq!(app.map.selected, Some(TASK_CELL), "the menu stays open");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None, "the next Escape closes the menu");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn the_rename_form_closes_the_status_list() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);

    click(&ctx, &mut app, "Automatic");
    let blocked = text_position(&frame(&ctx, &mut app, Vec::new()), "Blocked");
    frame(&ctx, &mut app, typed("rn"));
    assert!(app.saved.form.is_some(), "the rename form is open");
    click_at(&ctx, &mut app, blocked);
    assert!(!app.task_menu.command_pending(), "the click sends nothing");
    assert_eq!(saved_status(&app_data, &id), None, "nothing is saved");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}
