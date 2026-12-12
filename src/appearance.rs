use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tonic::Status;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    page_title: Option<String>,
    /// PNG, WebP or SVG file under assets/.
    icon: Option<String>,
    /// #RRGGBB
    theme_color: Option<String>,
    /// #RRGGBB
    background_color: Option<String>,
}

fn color(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|c| c.is_ascii_hexdigit())
}

pub fn validate(version: &Value) -> Result<(), Status> {
    let Some(settings) = version.get("appearance") else {
        return Ok(());
    };
    let settings = Settings::deserialize(settings)
        .map_err(|_| Status::invalid_argument("Invalid appearance settings"))?;
    if [settings.theme_color, settings.background_color]
        .iter()
        .flatten()
        .any(|v| !color(v))
    {
        return Err(Status::invalid_argument("Use #RRGGBB colors"));
    }
    if let Some(path) = settings.icon
        && (!path.starts_with("assets/")
            || !matches!(
                path.to_ascii_lowercase().rsplit('.').next(),
                Some("png" | "webp" | "svg")
            ))
    {
        return Err(Status::invalid_argument(
            "Use a PNG, WebP or SVG icon under assets/",
        ));
    }
    Ok(())
}

pub struct Appearance<'a> {
    pub title: String,
    pub background: &'a str,
    pub theme: &'a str,
    pub hash: Option<&'a str>,
}

impl<'a> Appearance<'a> {
    pub fn new(version: &'a Value) -> Self {
        let settings = version.get("appearance").unwrap_or(&version["pwa"]);
        let title = settings["pageTitle"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| version["title"].as_str())
            .unwrap_or("Artifacts");
        let hash = settings["icon"].as_str().and_then(|path| {
            version["files"]
                .as_array()?
                .iter()
                .find(|f| f["path"] == path)?["data"]["sha256"]
                .as_str()
        });
        Self {
            title: title
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
            background: settings["backgroundColor"]
                .as_str()
                .filter(|c| color(c))
                .unwrap_or("#ffffff"),
            theme: settings["themeColor"]
                .as_str()
                .filter(|c| color(c))
                .unwrap_or("#162235"),
            hash,
        }
    }

    pub fn head(&self, root: &str, build: uuid::Uuid) -> String {
        format!(
            r#"<title>{}</title><meta name="theme-color" content="{}">
          <link rel="icon" type="image/png" sizes="32x32" href="{root}_pwa/32.png?v={build}">
          <link rel="apple-touch-icon" sizes="180x180" href="{root}_pwa/180.png?v={build}">"#,
            self.title, self.theme
        )
    }
}
