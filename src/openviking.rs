use anyhow::{Context, Result, ensure};
use reqwest::Url;

pub(crate) fn base_url(value: &str) -> Result<Url> {
    let value = value.trim().trim_end_matches('/');
    let url = Url::parse(&format!("{value}/")).context("OpenViking API URL 无效")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "OpenViking API URL 必须是有效的 HTTP 或 HTTPS 服务地址"
    );
    Ok(url)
}
