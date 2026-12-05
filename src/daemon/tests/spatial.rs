use super::support::{ServiceFixture, create, request};
use serde_json::json;

#[test]
fn a_placed_task_reaches_a_subscriber_and_keeps_its_hex_after_restart() {
    let mut fixture = ServiceFixture::new();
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
