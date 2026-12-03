#[allow(dead_code)] // Each integration binary uses a different subset of the shared harness.
mod support;
use serde_json::json;
use support::{Daemon, PROTOCOL_VERSION, create, request};

#[test]
fn layout_events_reach_another_client_and_survive_restart_without_touching_task_revisions() {
    let mut daemon = Daemon::new();
    daemon.start();
    let saved = daemon.client().call(&create(&daemon, "save"));
    let task = &saved["change"]["todo"];
    let mut subscriber = daemon.client();
    let initial = subscriber.call(
        &json!({"version":PROTOCOL_VERSION,"kind":"subscribe","request_id":"watch","after":null}),
    );
    assert_eq!(
        initial["placements"].as_array().expect("placements").len(),
        2
    );
    let movement = json!({"version":PROTOCOL_VERSION,"kind":"move_layout","request_id":"move","target":{"kind":"task","id":task["id"]},"expected_revision":1,"x":140,"y":-25});
    let moved = daemon.client().call(&movement);
    assert_eq!(moved["kind"], "layout", "{moved}");
    let event = subscriber.receive();
    assert_eq!(event["events"][0]["event_type"], "MapPositionChanged");
    assert_eq!(
        event["events"][0]["payload"]["placement"],
        moved["placement"]
    );
    assert_eq!(
        daemon.client().call(&movement),
        moved,
        "duplicate transport retry"
    );
    let mut get = request("get_todo", "get");
    get["id"] = task["id"].clone();
    assert_eq!(
        daemon.client().call(&get)["todo"],
        *task,
        "map changes are separate from task approval revisions"
    );
    drop(subscriber);
    daemon.stop();
    daemon.start();
    let after = daemon.client().call(&request("snapshot", "reopen"));
    assert!(
        after["placements"]
            .as_array()
            .expect("positions")
            .contains(&moved["placement"])
    );
    assert_eq!(after["todos"][0], *task);
    let invalid = json!({"version":PROTOCOL_VERSION,"kind":"move_layout","request_id":"invalid","target":{"kind":"task","id":task["id"]},"expected_revision":2,"x":-2147483648i64,"y":0});
    assert_eq!(daemon.client().call(&invalid)["code"], "validation");
    let stale = json!({"version":PROTOCOL_VERSION,"kind":"move_layout","request_id":"stale","target":{"kind":"task","id":task["id"]},"expected_revision":1,"x":0,"y":0});
    assert_eq!(daemon.client().call(&stale)["code"], "stale_layout");
    let deleted=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"delete_todo","request_id":"delete","id":task["id"],"expected_revision":1}));
    assert_eq!(deleted["kind"], "deleted");
    let mut unknown = movement;
    unknown["request_id"] = json!("new-move");
    unknown["expected_revision"] = json!(2);
    assert_eq!(daemon.client().call(&unknown)["code"], "not_found");
    daemon.stop();
}

#[test]
fn output_preview_rejects_unknown_or_unowned_execution_references() {
    let mut daemon = Daemon::new();
    daemon.start();
    let saved = daemon.client().call(&create(&daemon, "save"));
    let request = json!({"version":PROTOCOL_VERSION,"kind":"read_preview","request_id":"preview","id":saved["change"]["todo"]["id"],"execution_id":"not-recorded"});
    assert_eq!(daemon.client().call(&request)["code"], "not_found");
    let snapshot = daemon.client().call(&support::request("snapshot", "after"));
    assert_eq!(snapshot["todos"][0], saved["change"]["todo"]);
    assert_eq!(snapshot["cursor"], saved["cursor"], "preview is read only");
    daemon.stop();
}
