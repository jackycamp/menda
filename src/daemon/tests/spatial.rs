use super::support::{DaemonFixture, create, request};
use serde_json::json;

#[test]
fn a_placed_task_reaches_a_subscriber_and_keeps_its_hex_after_restart() {
    let mut fixture = DaemonFixture::new();
    fixture.start();
    let original = fixture.client().call(&create(&fixture, "save"));
    let project = &original["change"]["project"];
    let mut subscriber = fixture.client();
    let mut subscription = request("subscribe", "watch");
    subscription["after"] = json!(null);
    let initial = subscriber.call(&subscription);
    assert_eq!(
        initial["placements"].as_array().expect("placements").len(),
        2
    );

    let mut creation = request("create_territory_task", "place");
    creation["project_id"] = project["id"].clone();
    creation["title"] = json!("Placed task");
    creation["objective"] = json!("Test layout persistence");
    let placed = fixture.client().call(&creation);
    assert_eq!(placed["kind"], "mutation", "{placed}");
    let task = &placed["change"]["todo"];
    let update = subscriber.receive();
    assert_eq!(update["events"][0]["event_type"], "WorkstreamCreated");
    assert_eq!(update["events"][0]["payload"]["todo"], *task);
    assert_eq!(fixture.client().call(&creation), placed);

    let before = fixture.client().call(&request("get_layout", "layout"));
    let placements = before["placements"].as_array().expect("positions");
    assert_eq!(placements.len(), 3);
    let placement = placements
        .iter()
        .find(|entry| entry["target"]["id"] == task["id"])
        .expect("new task has a placement");
    assert_eq!(placement["target"]["kind"], "task");
    let hex = placement["hex"].as_array().expect("axial coordinates");
    assert_eq!(hex.len(), 2);
    assert!(hex.iter().all(serde_json::Value::is_i64));

    drop(subscriber);
    fixture.stop();
    fixture.start();
    let after = fixture.client().call(&request("snapshot", "reopen"));
    assert_eq!(after["placements"], before["placements"]);
    assert!(after["todos"].as_array().expect("tasks").contains(task));
    assert!(
        after["todos"]
            .as_array()
            .expect("tasks")
            .contains(&original["change"]["todo"])
    );
    fixture.stop();
}

#[test]
fn a_moved_task_reaches_a_subscriber_and_keeps_its_hex_after_restart() {
    let mut fixture = DaemonFixture::new();
    fixture.start();
    let created = fixture.client().call(&create(&fixture, "save"));
    let task = created["change"]["todo"]["id"].clone();
    let mut subscriber = fixture.client();
    let mut subscription = request("subscribe", "watch");
    subscription["after"] = json!(null);
    let initial = subscriber.call(&subscription);
    let placement = initial["placements"]
        .as_array()
        .expect("placements")
        .iter()
        .find(|placement| placement["target"]["id"] == task)
        .expect("the task has a placement")
        .clone();
    assert_eq!(
        placement["hex"],
        json!([0, 0]),
        "the first task takes the anchor"
    );

    let mut command = request("move_task", "move");
    command["id"] = task.clone();
    command["from"] = json!([0, 0]);
    command["to"] = json!([0, 1]);
    let moved = fixture.client().call(&command);
    assert_eq!(moved["kind"], "moved", "{moved}");
    assert_eq!(moved["placement"]["hex"], json!([0, 1]));
    assert_eq!(
        moved["placement"]["revision"],
        placement["revision"].as_i64().expect("revision") + 1
    );
    let update = subscriber.receive();
    let event = &update["events"][0];
    assert_eq!(event["event_type"], "MapPositionChanged", "{update}");
    assert_eq!(event["workstream_id"], json!(null));
    assert_eq!(event["payload"]["placement"], moved["placement"]);
    assert_eq!(fixture.client().call(&command), moved);

    drop(subscriber);
    fixture.stop();
    fixture.start();
    let after = fixture.client().call(&request("snapshot", "reopen"));
    assert!(
        after["placements"]
            .as_array()
            .expect("placements")
            .contains(&moved["placement"]),
        "{after}"
    );
    fixture.stop();
}
