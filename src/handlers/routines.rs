//! Routines: the database's functions (`DEFINE FUNCTION`), read from
//! `INFO FOR DB`.
//!
//! SurrealDB has no stored procedures and does not overload functions, so
//! every routine is a `FUNCTION` and its name identifies it: `identity_args`
//! is left out. The plugin is read-only and does not declare
//! `routine_management`, so the host offers no Run, Edit or Drop; it shows
//! the list, the arguments and the definition.

use serde_json::{json, Value as Json};

use crate::error::PluginError;
use crate::handlers::metadata::{definitions, query_ok};
use crate::handlers::{require_database, session_config, Context};
use crate::models::SessionConfig;
use crate::utils::define::{parse_function, FunctionDef};

pub async fn get_routines(ctx: &Context, params: &Json) -> Result<Json, PluginError> {
    let config = session_config(params)?;
    require_database(&config)?;
    let functions = functions(ctx, &config).await?;
    Ok(Json::Array(
        functions
            .iter()
            .map(|(f, _)| json!({ "name": f.name, "routine_type": "FUNCTION" }))
            .collect(),
    ))
}

pub async fn get_routine_parameters(ctx: &Context, params: &Json) -> Result<Json, PluginError> {
    let (function, _) = find(ctx, params).await?;
    Ok(Json::Array(parameters(&function)))
}

/// The `DEFINE FUNCTION` statement, as the server prints it.
pub async fn get_routine_definition(ctx: &Context, params: &Json) -> Result<Json, PluginError> {
    let (_, definition) = find(ctx, params).await?;
    Ok(Json::String(definition))
}

/// The return type first, as an `OUT` entry without a name (the shape the
/// host's other drivers use), then each argument as `IN`, in order.
pub fn parameters(function: &FunctionDef) -> Vec<Json> {
    let returns = function
        .returns
        .iter()
        .map(|kind| json!({ "name": "", "data_type": kind, "mode": "OUT", "ordinal_position": 0 }));
    let args = function.args.iter().enumerate().map(|(i, (name, kind))| {
        json!({ "name": name, "data_type": kind, "mode": "IN", "ordinal_position": i + 1 })
    });
    returns.chain(args).collect()
}

/// Every function of the selected database, parsed, with its statement,
/// sorted by name.
async fn functions(
    ctx: &Context,
    config: &SessionConfig,
) -> Result<Vec<(FunctionDef, String)>, PluginError> {
    let defs = ctx
        .sessions
        .with_session(config, |session| async move {
            let info = query_ok(&session, "INFO FOR DB", vec![]).await?;
            Ok(definitions(info.first(), "functions"))
        })
        .await?;
    Ok(sorted_functions(defs))
}

pub fn sorted_functions(defs: Vec<(String, String)>) -> Vec<(FunctionDef, String)> {
    let mut functions: Vec<(FunctionDef, String)> = defs
        .into_iter()
        .filter_map(|(_, def)| parse_function(&def).map(|f| (f, def)))
        .collect();
    functions.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    functions
}

async fn find(ctx: &Context, params: &Json) -> Result<(FunctionDef, String), PluginError> {
    let config = session_config(params)?;
    require_database(&config)?;
    let name = routine_param(params)?;
    functions(ctx, &config)
        .await?
        .into_iter()
        .find(|(f, _)| f.name == name)
        .ok_or_else(|| {
            PluginError::invalid_params(format!(
                "Function `{name}` does not exist in {}",
                config.target()
            ))
        })
}

fn routine_param(params: &Json) -> Result<&str, PluginError> {
    params
        .get("routine")
        .or_else(|| params.get("routine_name"))
        .and_then(Json::as_str)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| PluginError::invalid_params("missing string parameter `routine`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_are_parsed_sorted_and_keep_their_statement() {
        let greet =
            "DEFINE FUNCTION fn::greet($name: string) -> string { RETURN $name; } PERMISSIONS FULL";
        let now = "DEFINE FUNCTION fn::a::now() { RETURN time::now(); } PERMISSIONS FULL";
        let functions = sorted_functions(vec![
            ("greet".into(), greet.into()),
            ("a::now".into(), now.into()),
            ("broken".into(), "not a definition".into()),
        ]);
        let names: Vec<&str> = functions.iter().map(|(f, _)| f.name.as_str()).collect();
        assert_eq!(names, ["fn::a::now", "fn::greet"]);
        assert_eq!(functions[1].1, greet);
    }

    #[test]
    fn parameters_list_the_return_type_then_the_arguments() {
        let f = parse_function(
            "DEFINE FUNCTION fn::clamp($v: number, $range: array<number, 2>) -> number { RETURN $v; } PERMISSIONS FULL",
        )
        .unwrap();
        assert_eq!(
            parameters(&f),
            [
                json!({ "name": "", "data_type": "number", "mode": "OUT", "ordinal_position": 0 }),
                json!({ "name": "v", "data_type": "number", "mode": "IN", "ordinal_position": 1 }),
                json!({ "name": "range", "data_type": "array<number, 2>", "mode": "IN", "ordinal_position": 2 }),
            ]
        );
    }

    #[test]
    fn a_function_without_a_return_type_has_only_its_arguments() {
        let f =
            parse_function("DEFINE FUNCTION fn::now() { RETURN time::now(); } PERMISSIONS FULL")
                .unwrap();
        assert!(parameters(&f).is_empty());
    }

    #[test]
    fn the_routine_name_is_required() {
        let e = routine_param(&json!({})).unwrap_err();
        assert!(e.message.contains("routine"), "{}", e.message);
        assert_eq!(
            routine_param(&json!({ "routine": "fn::x" })).unwrap(),
            "fn::x"
        );
        assert_eq!(
            routine_param(&json!({ "routine_name": "fn::y" })).unwrap(),
            "fn::y"
        );
    }
}
