use super::{ApiResult, WebState};
use crate::knowledge::{Draft, Recall};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

#[derive(Deserialize)]
pub(super) struct Scope {
    #[serde(default)]
    requirement_id: String,
    q: Option<String>,
    revision: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct Update {
    revision: i64,
    note: Draft,
}

fn validate(state: &WebState, project: &str, requirement: &str) -> Result<()> {
    Uuid::parse_str(project)?;
    if requirement.is_empty() {
        ensure!(
            state.local.projects()?.iter().any(|p| p.id == project),
            "project not found"
        );
    } else {
        Uuid::parse_str(requirement)?;
        let (owner, _) = state.workflow.requirement(requirement)?;
        ensure!(
            owner.id == project,
            "requirement does not belong to the project"
        );
    }
    Ok(())
}

pub(super) async fn list(
    State(state): State<WebState>,
    Path(project): Path<String>,
    Query(scope): Query<Scope>,
) -> ApiResult {
    let requirement = scope.requirement_id;
    validate(&state, &project, &requirement)?;
    let notes = if let Some(q) = scope.q {
        crate::workflow::bounded(&q, 2400)?;
        state
            .local
            .knowledge
            .search(&Recall {
                project,
                requirement,
                query: q,
            })
            .await?
    } else {
        state.local.knowledge.list(&project, &requirement).await?
    };
    Ok(Json(
        json!({"notes": notes, "index_configured": state.local.knowledge.configured()}),
    ))
}

pub(super) async fn create(
    State(state): State<WebState>,
    Path(project): Path<String>,
    Query(scope): Query<Scope>,
    Json(body): Json<Draft>,
) -> ApiResult {
    validate(&state, &project, &scope.requirement_id)?;
    let note = state
        .local
        .knowledge
        .save(&project, &scope.requirement_id, None, body)
        .await?;
    Ok(Json(json!({"note":note})))
}

pub(super) async fn update(
    State(state): State<WebState>,
    Path((project, id)): Path<(String, String)>,
    Query(scope): Query<Scope>,
    Json(body): Json<Update>,
) -> ApiResult {
    validate(&state, &project, &scope.requirement_id)?;
    let note = state
        .local
        .knowledge
        .save(
            &project,
            &scope.requirement_id,
            Some((&id, body.revision)),
            body.note,
        )
        .await?;
    Ok(Json(json!({"note":note})))
}

pub(super) async fn remove(
    State(state): State<WebState>,
    Path((project, id)): Path<(String, String)>,
    Query(scope): Query<Scope>,
) -> ApiResult {
    validate(&state, &project, &scope.requirement_id)?;
    state
        .local
        .knowledge
        .remove(
            &project,
            &scope.requirement_id,
            &id,
            scope.revision.context("missing knowledge revision")?,
        )
        .await?;
    Ok(Json(json!({"removed":id})))
}

pub(super) async fn rebuild(State(state): State<WebState>) -> ApiResult {
    state.local.knowledge.rebuild().await?;
    Ok(Json(json!({"queued":true})))
}
