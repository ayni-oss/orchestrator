//! Terminal draft capability: no owner IDs, existing-plan mutation or approval.
use serde_json::{Value, json};

pub fn tool() -> Value {
    proposal(false)
}

/// Only the repository-scoped planner can propose checks or expanded writes.
#[must_use]
pub fn engineering_tool() -> Value {
    proposal(true)
}

fn grant() -> Value {
    let path_list = |max: usize| json!({"type":"array","maxItems":max,"items":{"type":"string","maxLength":256}});
    let name = json!({"type":"string","maxLength":64});
    let probe = json!({
        "type":"object","additionalProperties":false,
        "properties":{
            "id":name,"bin":name,
            "args":{"type":"array","maxItems":16,"items":{"type":"string","maxLength":8192}},
            "expected_stdout":{"type":"string","maxLength":4096},"expect_success":{"type":"boolean"}
        },
        "required":["id","bin","args","expected_stdout","expect_success"]
    });
    let grant = json!({
        "type":"object","additionalProperties":false,
        "properties":{
            "read":path_list(64),"edit":path_list(16),"create":path_list(16),"delete":path_list(16),
            "commands":{"type":"array","maxItems":2,"items":{"type":"string","enum":["cargo-build","cargo-test"]}},
            "checks":{"type":"array","minItems":1,"maxItems":16,"items":probe},
            "max_rounds":{"type":"integer","minimum":1,"maximum":8}
        },
        "required":["read","edit","create","delete","commands","checks","max_rounds"]
    });
    json!({
        "description":"Proposed Rust run for human review. Pair with allowance. Match read to source_paths. Edit or delete only read paths. Create new paths separately. Use null for work without executable checks.",
        "anyOf":[{"type":"null"},grant]
    })
}

fn proposal(engineering: bool) -> Value {
    let text = |max: usize| json!({"type":"string","maxLength":max});
    let items = json!({"type":"array","maxItems":16,"items":text(2048)});
    let allowance = json!({
        "description":"Proposed initial run limits. Use null to leave limits for execution review.",
        "anyOf":[
            {"type":"null"},
            {"type":"object","additionalProperties":false,
             "properties":{
                 "max_seconds":{"type":"integer","minimum":1,"maximum":3600},
                 "max_tokens":{"type":"integer","minimum":1,"maximum":200_000}
             },
             "required":["max_seconds","max_tokens"]}
        ]
    });
    let mut task = json!({"type":"object","additionalProperties":false,
        "properties":{
            "key":text(64),"objective":text(4096),"scope":text(4096),
            "out_of_scope":text(4096),"acceptance_criteria":items,
            "repository":text(1024),"source_ref":text(256),"execution_limits":text(2048),
            "unresolved_inputs":items, "depends_on":{"type":"array","maxItems":31,"items":text(64)}, "source_paths":{"type":"array","maxItems":64,"items":text(256)},
            "allowance":allowance
        },
        "required":["key","objective","scope","out_of_scope","acceptance_criteria","repository","source_ref","execution_limits","unresolved_inputs","depends_on","source_paths","allowance"]});
    if engineering {
        task["properties"]["engineering"] = grant();
        task["properties"]["judgment_ids"] = json!({
            "type":"array","maxItems":15,"items":{"type":"string","maxLength":64},
            "description":"Distinct IDs for additional operator judgments. List one acceptance criterion per executable check, followed by one per judgment. Empty for null engineering."
        });
        if let Some(fields) = task["required"].as_array_mut() {
            fields.extend([json!("engineering"), json!("judgment_ids")]);
        }
    }
    json!({"type":"function","name":"propose_plan","strict":true,
        "description":"Propose one new plan in this conversation for human review after discussing scope and constraints. This terminal draft capability cannot approve or execute work. Submit alone, without other tool calls. Keep canonical content within 32768 UTF-8 bytes and all arguments within 40960 bytes. Evidence strings are unverified declarations; identify their source and uncertainty. Put assumptions and unresolved questions explicitly in the draft.",
        "parameters":{"type":"object","additionalProperties":false,
            "properties":{
                "content":{"type":"object","additionalProperties":false,
                    "properties":{"title":text(256),"objective":text(4096),"scope":text(4096),"out_of_scope":text(4096),"constraints":items,"unresolved_questions":items,"tasks":{"type":"array","maxItems":32,"items":task}},
                    "required":["title","objective","scope","out_of_scope","constraints","unresolved_questions","tasks"]},
                "assumptions":items,"evidence":items
            },"required":["content","assumptions","evidence"]}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_proposals_require_explicit_optional_permissions_and_strict_probes() {
        let select = "/parameters/properties/content/properties/tasks/items";
        let initial = tool();
        assert!(
            initial
                .pointer(select)
                .is_some_and(|task| task["properties"].get("engineering").is_none())
        );
        let extended = engineering_tool();
        let task = &extended["parameters"]["properties"]["content"]["properties"]["tasks"]["items"];
        let grant = &task["properties"]["engineering"]["anyOf"][1];
        let probe = &grant["properties"]["checks"]["items"];
        for object in [task, grant, probe] {
            assert_eq!(object["additionalProperties"], false);
            assert!(
                object["properties"]
                    .as_object()
                    .is_some_and(|fields| fields.keys().all(|key| object["required"]
                        .as_array()
                        .is_some_and(|names| names.contains(&json!(key)))))
            );
        }
        assert_eq!(
            grant["properties"]["commands"]["items"]["enum"],
            json!(["cargo-build", "cargo-test"])
        );
        assert_eq!(grant["properties"]["max_rounds"]["maximum"], 8);
        assert_eq!(probe["properties"]["expected_stdout"]["maxLength"], 4096);
    }

    #[test]
    fn strict_drafts_require_null_or_both_run_limits() {
        let schema = tool();
        let task = &schema["parameters"]["properties"]["content"]["properties"]["tasks"]["items"];
        assert!(
            task["required"]
                .as_array()
                .is_some_and(|fields| fields.contains(&json!("allowance")))
        );
        let choices = &task["properties"]["allowance"]["anyOf"];
        assert_eq!(choices[0]["type"], "null");
        assert_eq!(choices[1]["additionalProperties"], false);
        assert_eq!(choices[1]["required"], json!(["max_seconds", "max_tokens"]));
        for (field, max) in [("max_seconds", 3_600), ("max_tokens", 200_000)] {
            assert_eq!(choices[1]["properties"][field]["minimum"], 1);
            assert_eq!(choices[1]["properties"][field]["maximum"], max);
        }
    }
}
