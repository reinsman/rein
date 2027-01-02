//! Theme files belong to the local daemon, independent of browser storage.
use super::{ApiResult, WebState};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::fs;
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
pub(super) struct Theme {
    name: String,
    light: Palette,
    dark: Palette,
}

#[derive(Deserialize, Serialize)]
struct Palette {
    primary: String,
    accent: String,
    foreground: String,
    background: String,
    sidebar: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    decoration: Option<Decoration>,
}

#[derive(Deserialize, Serialize)]
struct Decoration {
    image: String,
    opacity: u8,
    size: u8,
    position: String,
    tint: String,
}

impl Theme {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty() && self.name.chars().count() <= 64,
            "主题名称应为 1–64 个字符"
        );
        for p in [&self.light, &self.dark] {
            for color in [
                &p.primary,
                &p.accent,
                &p.foreground,
                &p.background,
                &p.sidebar,
            ] {
                ensure!(
                    color.len() == 7
                        && color.starts_with('#')
                        && color[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                    "颜色格式错误"
                );
            }
            if let Some(d) = &p.decoration {
                ensure!(
                    d.opacity <= 100
                        && (1..=100).contains(&d.size)
                        && matches!(d.position.as_str(), "top" | "center" | "bottom")
                        && matches!(d.tint.as_str(), "original" | "primary" | "accent"),
                    "侧栏装饰参数错误"
                );
                // Imported images are rasterized in the browser. Never store arbitrary HTML or SVG.
                ensure!(
                    d.image == "/icons/ram.svg"
                        || (d.image.len() <= 450_000
                            && d.image.starts_with("data:image/png;base64,iVBORw0KGgo")
                            && d.image[22..]
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric()
                                    || matches!(b, b'+' | b'/' | b'='))),
                    "侧栏图片格式或大小错误"
                );
            }
        }
        Ok(())
    }
}

pub(super) async fn list(State(s): State<WebState>) -> ApiResult {
    let root = s.local.directory.join("themes");
    let mut entries = match fs::read_dir(root).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Json(json!({}))),
        Err(e) => return Err(anyhow::Error::from(e).into()),
    };
    let mut result = std::collections::BTreeMap::new();
    while let Some(entry) = entries.next_entry().await.context("读取主题目录失败")? {
        let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        if !entry
            .file_type()
            .await
            .context("检查主题目录失败")?
            .is_dir()
        {
            continue;
        }
        let Ok(data) = fs::read(entry.path().join("theme.json")).await else {
            continue;
        };
        if let Ok(theme) = serde_json::from_slice::<Theme>(&data)
            && theme.validate().is_ok()
        {
            result.insert(id.to_string(), theme);
        }
    }
    Ok(Json(json!(result)))
}

pub(super) async fn save(
    State(s): State<WebState>,
    Path(id): Path<Uuid>,
    Json(theme): Json<Theme>,
) -> ApiResult {
    theme.validate()?;
    let dir = s.local.directory.join("themes").join(id.to_string());
    fs::create_dir_all(&dir).await.context("创建主题目录失败")?;
    let temp = dir.join(format!("{}.tmp", Uuid::new_v4()));
    let data = serde_json::to_vec_pretty(&theme).context("主题序列化失败")?;
    fs::write(&temp, data).await.context("写入主题失败")?;
    fs::rename(temp, dir.join("theme.json"))
        .await
        .context("保存主题失败")?;
    Ok(Json(json!({"id":id.to_string()})))
}

pub(super) async fn remove(State(s): State<WebState>, Path(id): Path<Uuid>) -> ApiResult {
    let dir = s.local.directory.join("themes").join(id.to_string());
    fs::remove_file(dir.join("theme.json"))
        .await
        .context("删除主题失败")?;
    let _ = fs::remove_dir(dir).await;
    Ok(Json(json!({})))
}
