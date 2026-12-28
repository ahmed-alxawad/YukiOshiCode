//! The handbook tool. It needs no job and no secret, so every agent gets it, even without jobs.

use serde_json::Value;
use yukioshi_agent_handbook::{SearchParams, get, search};

/// Answers a question in plain words, or returns the record with the given id.
pub fn run(args: &Value) -> Result<String, String> {
    if let Some(id) =
        args.get("id").and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty())
    {
        return match get(id)? {
            Some(record) => serde_json::to_string(record).map_err(|error| error.to_string()),
            None => {
                Err(format!("no handbook record has the id '{id}'; ask with a question instead"))
            }
        };
    }
    let question = args
        .get("question")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|question| !question.is_empty())
        .ok_or("the handbook needs a question in plain words, or an id")?;
    let answer = search(&SearchParams {
        query: question.to_string(),
        agent: None,
        system: None,
        limit: None,
    })?;
    Ok(answer.text)
}
