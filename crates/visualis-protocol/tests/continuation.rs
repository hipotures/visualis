use serde_json::{Value, json};
use visualis_protocol::{compatible, continuation::check_ancestor, validate_definition};

fn pair() -> (Value, Value) {
    let mut x: Value = serde_json::from_str(include_str!(
        "../../../protocol/examples/demo-tensor/definition.json"
    ))
    .unwrap();
    x["session"] = json!({"id":"one","title":"Session","group_id":"g","group_title":"Trial","planned_trials":10});
    x["run"] = json!({"budget_s":120,"work_id":"free-rank"});
    let mut y = x.clone();
    y["title"] = json!("Next segment");
    y["run"]["budget_s"] = json!(60);
    y["experiment_id"] = json!("next");
    y["continuation"] = json!({"from":x["experiment_id"]});
    (x, y)
}

#[test]
fn same_session_and_objective_across_distinct_runs() {
    let (x, mut y) = pair();
    y["widgets"][0]["title"] = json!("New chart");
    validate_definition(&y).unwrap();
    check_ancestor(&y, &x).unwrap();
    for field in ["id", "group_id", "title", "group_title", "planned_trials"] {
        let mut bad = y.clone();
        bad["session"][field] = if field == "planned_trials" {
            json!(9)
        } else {
            json!("other")
        };
        validate_definition(&bad).unwrap();
        assert!(check_ancestor(&bad, &x).is_err());
    }
    let mut bad = y.clone();
    bad["run"]["work_id"] = json!("another");
    assert!(check_ancestor(&bad, &x).is_err());
    bad = y.clone();
    bad["datasets"][0]["dimensions"][2]["unit"] = json!("kW");
    assert!(check_ancestor(&bad, &x).is_err());
    y.as_object_mut().unwrap().remove("session");
    assert!(validate_definition(&y).is_err());
    assert!(check_ancestor(&y, &x).is_err());
}

#[test]
fn link_can_be_added_once_and_never_redirected() {
    let (_, mut linked) = pair();
    let mut initial = linked.clone();
    initial.as_object_mut().unwrap().remove("continuation");
    linked["version"] = json!(2);
    compatible(&initial, &linked).unwrap();
    compatible(&linked, &initial).unwrap();
    let mut changed = linked.clone();
    changed["version"] = json!(3);
    changed["continuation"]["from"] = json!("someone-else");
    assert!(compatible(&linked, &changed).is_err());
    assert!(compatible(&changed, &linked).is_err());
    changed.as_object_mut().unwrap().remove("continuation");
    assert!(compatible(&linked, &changed).is_err());
    linked["continuation"]["from"] = linked["experiment_id"].clone();
    assert!(validate_definition(&linked).is_err());
}

#[test]
fn clocks_have_declared_second_units() {
    let (_, mut y) = pair();
    for fields in [
        json!(["time"]),
        json!(["missing"]),
        json!(["gpu"]),
        json!(["rank", "rank"]),
    ] {
        y["continuation"]["elapsed"] = fields;
        assert!(validate_definition(&y).is_err());
    }
    y["continuation"]["elapsed"] = json!(["gpu"]);
    y["datasets"][0]["dimensions"][2]["unit"] = json!("s");
    validate_definition(&y).unwrap();
    // The link also applies to rows from a retired dataset in the same run.
    let mut before = y.clone();
    before.as_object_mut().unwrap().remove("continuation");
    before["datasets"][0]["id"] = json!("retired");
    before["datasets"][0]["dimensions"][2]["unit"] = json!("%");
    y["version"] = json!(2);
    assert!(compatible(&before, &y).is_err());
    assert!(compatible(&y, &before).is_err());
}
