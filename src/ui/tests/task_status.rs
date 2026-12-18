use std::time::{Duration, Instant};

use eframe::egui::{Color32, Context as UiContext, FullOutput, Key, Modifiers};

use super::support::{
    TASK_CELL, card_fixture, card_text, click, click_at, escape, find_text, find_text_in, frame,
    one_saved_task, open_task_menu, press, settle, task_menu_rect, text_position, text_shapes,
    typed, wait_for,
};
use crate::app_data::AppData;
use crate::ipc::{Operation, ResponseBody, client};
use crate::ui::map::Status;
use crate::ui::{App, install_icon_font, runtime};

fn shown_status(app: &App, id: &str) -> Option<Status> {
    app.map
        .world
        .tasks
        .iter()
        .find(|task| task.id.as_deref() == Some(id))
        .map(|task| task.activity.kind)
}

fn saved_status(app_data: &AppData, id: &str) -> Option<String> {
    rusqlite::Connection::open(app_data.root.join("menda.db"))
        .expect("read store")
        .query_row("SELECT manual_status FROM tasks WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .expect("saved status")
}

fn text_rows(output: &FullOutput, label: &str) -> Vec<f32> {
    text_shapes(output)
        .into_iter()
        .filter(|text| text.galley.text() == label)
        .map(|text| text.pos.y + text.galley.rect.center().y)
        .collect()
}

fn text_color(output: &FullOutput, label: &str) -> Option<Color32> {
    text_shapes(output)
        .into_iter()
        .find(|text| text.galley.text() == label)
        .and_then(|text| text.galley.job.sections.first())
        .map(|section| section.format.color)
}

#[test]
fn the_overview_status_list_sets_and_clears_a_manual_status() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);

    let output = frame(&ctx, &mut app, Vec::new());
    let menu = task_menu_rect(&ctx);
    let label = find_text_in(&output, menu, "Status").expect("Overview shows the status list");
    let shown = find_text_in(&output, menu, "Automatic").expect("an unset status is Automatic");
    let start = find_text_in(&output, menu, "Open Codex").expect("the start buttons show");
    assert!(
        (label.y - shown.y).abs() < 1.0 && shown.y < start.y,
        "the status list shows above the start buttons: {label:?}, {shown:?}, {start:?}"
    );

    frame(&ctx, &mut app, typed("rn"));
    assert!(app.saved.form.is_some(), "the rename form is open");
    click(&ctx, &mut app, "Automatic");
    assert!(
        find_text(&frame(&ctx, &mut app, Vec::new()), "Blocked").is_none(),
        "the rename form disables the status list"
    );
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(app.saved.form.is_none(), "Escape closes the rename form");
    assert_eq!(app.map.selected, Some(TASK_CELL));

    click(&ctx, &mut app, "Automatic");
    let output = frame(&ctx, &mut app, Vec::new());
    let choices = [
        "Idle",
        "Running",
        "Waiting on you",
        "Blocked",
        "Failed",
        "Completed",
        "Stopped",
    ];
    let rows: Vec<f32> = choices
        .iter()
        .map(|choice| match text_rows(&output, choice).as_slice() {
            [row] => *row,
            other => panic!("expected one {choice:?} in the list, found {other:?}"),
        })
        .collect();
    let step = rows[1] - rows[0];
    assert!(
        step > 0.0
            && rows
                .windows(2)
                .all(|pair| (pair[1] - pair[0] - step).abs() < 1.0),
        "the choices show in order: {rows:?}"
    );
    assert!(
        text_rows(&output, "Automatic")
            .iter()
            .any(|row| (rows[0] - row - step).abs() < 1.0),
        "Automatic is the first choice"
    );

    click(&ctx, &mut app, "Completed");
    wait_for(&ctx, &mut app, "the Completed status on the map", |app| {
        shown_status(app, &id) == Some(Status::Completed)
    });
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("completed"));
    assert_eq!(app.map.selected, Some(TASK_CELL), "the task stays selected");
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&output, "Task status · Completed").is_some());
    assert!(
        find_text_in(&output, menu, "Completed").is_some(),
        "the list shows the choice"
    );

    click(&ctx, &mut app, "Completed");
    click(&ctx, &mut app, "Automatic");
    wait_for(&ctx, &mut app, "the automatic status on the map", |app| {
        shown_status(app, &id) == Some(Status::Idle)
    });
    assert_eq!(saved_status(&app_data, &id), None);
    assert_eq!(app.map.selected, Some(TASK_CELL), "the task stays selected");
    assert!(card_text(&ctx, &mut app, "Automatic"));

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn a_stale_status_choice_shows_an_error_and_works_after_the_feed_catches_up() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);
    let database = rusqlite::Connection::open(app_data.root.join("menda.db")).expect("open store");
    database
        .execute("UPDATE tasks SET revision=revision+1 WHERE id=?1", [&id])
        .expect("change the revision without an event");

    let choose = |app: &mut App, choice: &str| {
        click(&ctx, app, "Automatic");
        click(&ctx, app, choice);
    };
    choose(&mut app, "Blocked");
    let error = "The task changed. Choose its status again.";
    let until = Instant::now() + crate::ui::TEST_DEADLINE;
    while !card_text(&ctx, &mut app, error) {
        assert!(
            Instant::now() < until,
            "timed out waiting for the stale error"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    let output = frame(&ctx, &mut app, Vec::new());
    assert_eq!(
        text_color(&output, error),
        Some(Color32::LIGHT_RED),
        "the error is red"
    );
    assert_eq!(saved_status(&app_data, &id), None, "nothing is saved");
    assert_eq!(shown_status(&app, &id), Some(Status::Idle));

    let revision: i64 = database
        .query_row("SELECT revision FROM tasks WHERE id=?1", [&id], |row| {
            row.get(0)
        })
        .expect("saved revision");
    let renamed = runtime().expect("client runtime").block_on(client::request(
        &app_data,
        Operation::RenameTodo {
            id: id.clone(),
            expected_revision: revision,
            title: "Renamed task".into(),
        },
    ));
    assert!(matches!(renamed, Ok(ResponseBody::Mutation { .. })));
    wait_for(&ctx, &mut app, "the feed to catch up", |app| {
        app.saved
            .feed
            .run_state(&id)
            .is_some_and(|state| state.revision == revision + 1)
    });
    choose(&mut app, "Blocked");
    wait_for(&ctx, &mut app, "the Blocked status on the map", |app| {
        shown_status(app, &id) == Some(Status::Blocked)
    });
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("blocked"));
    assert!(
        !card_text(&ctx, &mut app, error),
        "a saved choice clears the error"
    );

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn the_status_list_waits_for_saved_task_data() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    open_task_menu(&ctx, &mut app);
    assert!(card_text(&ctx, &mut app, "Waiting for saved task data."));
    click(&ctx, &mut app, "Automatic");
    assert!(
        !card_text(&ctx, &mut app, "Blocked"),
        "the status list does not open"
    );
}

#[test]
fn s_then_a_letter_sets_the_status_of_the_selected_task() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);
    let events = || -> i64 {
        rusqlite::Connection::open(app_data.root.join("menda.db"))
            .expect("read store")
            .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
            .expect("count events")
    };

    frame(&ctx, &mut app, typed("sb"));
    wait_for(&ctx, &mut app, "the Blocked status on the map", |app| {
        shown_status(app, &id) == Some(Status::Blocked)
    });
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("blocked"));
    assert_eq!(app.map.selected, Some(TASK_CELL), "the task stays selected");

    let saved = events();
    frame(&ctx, &mut app, typed("sb"));
    std::thread::sleep(Duration::from_millis(300));
    settle(&ctx, &mut app);
    assert_eq!(events(), saved, "the same status sends nothing");

    frame(&ctx, &mut app, typed("sa"));
    wait_for(&ctx, &mut app, "the automatic status on the map", |app| {
        shown_status(app, &id) == Some(Status::Idle)
    });
    assert_eq!(saved_status(&app_data, &id), None);
    assert!(app.saved.form.is_none(), "s a does not open the task form");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn escape_closes_an_open_status_list_before_the_menu() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (_app_data, daemon, mut app, _id) = one_saved_task(&directory, &ctx);
    let list_shown = |app: &mut App| card_text(&ctx, app, "Blocked");

    click(&ctx, &mut app, "Automatic");
    assert!(list_shown(&mut app), "the list opens");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(!list_shown(&mut app), "Escape closes the list");
    assert_eq!(app.map.selected, Some(TASK_CELL), "the menu stays open");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None, "the next Escape closes the menu");

    app.map.select(&ctx, Some(TASK_CELL));
    settle(&ctx, &mut app);
    click(&ctx, &mut app, "Automatic");
    assert!(list_shown(&mut app), "the list opens again");
    app.map.select(&ctx, Some((5, -2)));
    settle(&ctx, &mut app);
    app.map.select(&ctx, Some(TASK_CELL));
    settle(&ctx, &mut app);
    assert!(!list_shown(&mut app), "another card closes the list");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn the_status_list_closes_for_the_rename_form_and_another_tab() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);
    let list_shown = |app: &mut App| card_text(&ctx, app, "Blocked");

    click(&ctx, &mut app, "Automatic");
    let blocked = text_position(&frame(&ctx, &mut app, Vec::new()), "Blocked");
    frame(&ctx, &mut app, typed("rn"));
    assert!(app.saved.form.is_some(), "the rename form is open");
    assert!(!list_shown(&mut app), "the rename form closes the list");
    click_at(&ctx, &mut app, blocked);
    assert!(!list_shown(&mut app), "the list stays closed");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(app.saved.form.is_none(), "Escape closes the rename form");
    assert_eq!(saved_status(&app_data, &id), None, "nothing is saved");

    click(&ctx, &mut app, "Automatic");
    assert!(list_shown(&mut app), "the list opens");
    press(&ctx, &mut app, Key::Tab, Modifiers::CTRL);
    press(&ctx, &mut app, Key::Tab, Modifiers::CTRL | Modifiers::SHIFT);
    assert!(
        card_text(&ctx, &mut app, "Automatic"),
        "Overview shows again"
    );
    assert!(!list_shown(&mut app), "another tab closes the list");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}
