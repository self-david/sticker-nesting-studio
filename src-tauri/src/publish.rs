//! Publishes the library as a static site on Cloudflare Pages.
//!
//! The site is generated here, from the same rows the library shows: one page
//! per sticker, one per series, a search page and a «my stickers» page with the
//! groups built by the cart. Every sticker is published as a small WebP (320 px
//! on its longest side), never as the print artwork, so the site stays light.
//!
//! A group is a cart with quantities, and its link carries the order inside
//! itself (`/grupo/?d=<base64url>`), so the app can read it back and build the
//! print sheet without any server of its own.

use crate::db;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const API: &str = "https://api.cloudflare.com/client/v4";
const STORE_FILE: &str = "publish.json";
const SITE_DIR: &str = "site";
/// Longest side of the image the site serves: enough for a card, nothing more.
const TINY_PX: u32 = 320;
const TINY_QUALITY: f32 = 72.0;
const MAX_QTY: i64 = 200;
/// The token page with the two permissions this app needs already marked, so
/// creating it is «Continue» and «Create Token», nothing to configure by hand.
const TOKEN_PAGE: &str = "https://dash.cloudflare.com/profile/api-tokens?permissionGroupKeys=%5B%7B%22key%22%3A%22page%22%2C%22type%22%3A%22edit%22%7D%2C%7B%22key%22%3A%22account_settings%22%2C%22type%22%3A%22read%22%7D%2C%7B%22key%22%3A%22zone%22%2C%22type%22%3A%22read%22%7D%2C%7B%22key%22%3A%22dns%22%2C%22type%22%3A%22edit%22%7D%5D&accountId=%2A&zoneId=all&name=Sticker%20Nesting%20Studio";

/// Runs inside the in-app Cloudflare window. It reports the account id (from
/// the dashboard address) and a freshly created token (the 40-character value
/// the page shows once) by trying to navigate to a reserved address that the
/// window's navigation handler blocks and reads. Never leaves the machine.
const CLOUDFLARE_INIT_JS: &str = r##"
(function () {
  var sent = {};
  function post(kind, value) {
    if (!value || sent[kind + value]) return;
    sent[kind + value] = true;
    try { location.href = "https://sns-capture.invalid/" + kind + "/" + encodeURIComponent(value); } catch (err) {}
  }
  function account() {
    var hit = location.pathname.match(/^\/([0-9a-f]{32})(\/|$)/i);
    if (hit) post("account", hit[1]);
    var marked = document.querySelector("[data-account-id]");
    if (marked) {
      var value = (marked.getAttribute("data-account-id") || "").trim();
      if (/^[0-9a-f]{32}$/i.test(value)) post("account", value);
    }
  }
  function token() {
    if (!/token/i.test(location.pathname + location.hash)) return;
    var nodes = document.querySelectorAll("code,pre,textarea,input");
    for (var i = 0; i < nodes.length; i++) {
      var value = (nodes[i].value || nodes[i].textContent || "").trim();
      if (value.length !== 40) continue;
      if (!/^[A-Za-z0-9_-]{40}$/.test(value)) continue;
      if (/^[0-9a-f]{40}$/i.test(value)) continue;
      post("token", value);
      return;
    }
  }
  function tick() { account(); token(); }
  tick();
  document.addEventListener("DOMContentLoaded", tick);
  setInterval(tick, 1200);
})();
"##;

// --- settings ---------------------------------------------------------------

/// What the user types in Settings. The token never travels back to the webview.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Store {
    pub account_id: String,
    pub project: String,
    pub api_token: String,
    pub domain: String,
    /// Only true once the domain was added to the Pages project: a typed but
    /// unconnected domain never replaces the `pages.dev` address.
    pub domain_ok: bool,
    pub title: String,
    /// Where the last deployment ended up, so the card can offer the link.
    pub last_url: String,
    pub last_at: i64,
    pub last_stickers: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub account_id: String,
    pub project: String,
    pub domain: String,
    pub domain_ok: bool,
    pub title: String,
    pub has_token: bool,
    pub site_url: String,
    pub last_url: String,
    pub last_at: i64,
    pub last_stickers: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Input {
    pub account_id: String,
    pub project: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub domain: String,
    /// Empty means «keep the token already saved».
    #[serde(default)]
    pub api_token: String,
}

pub fn load(root: &Path) -> Store {
    fs::read_to_string(root.join(STORE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(root: &Path, store: &Store) -> Result<(), String> {
    let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    fs::write(root.join(STORE_FILE), text)
        .map_err(|e| format!("No se pudo guardar la configuración de publicación: {e}"))
}

/// `https://<project>.pages.dev`, or the custom domain once it is set.
pub fn site_url(store: &Store) -> String {
    let domain = store.domain.trim().trim_end_matches('/');
    if store.domain_ok && !domain.is_empty() {
        if domain.starts_with("http://") || domain.starts_with("https://") {
            return domain.trim_end_matches('/').to_string();
        }
        return format!("https://{domain}");
    }
    if store.project.trim().is_empty() {
        String::new()
    } else {
        format!("https://{}.pages.dev", store.project.trim())
    }
}

pub fn status(root: &Path) -> Status {
    let store = load(root);
    Status {
        site_url: site_url(&store),
        has_token: !store.api_token.trim().is_empty(),
        account_id: store.account_id,
        project: store.project,
        domain: store.domain,
        domain_ok: store.domain_ok,
        title: store.title,
        last_url: store.last_url,
        last_at: store.last_at,
        last_stickers: store.last_stickers,
    }
}

/// Validates and writes the settings. An empty token keeps the saved one.
pub fn configure(root: &Path, input: Input) -> Result<Status, String> {
    let project = input.project.trim().to_ascii_lowercase();
    if project.is_empty() {
        return Err("Escribe el nombre del proyecto de Cloudflare Pages".into());
    }
    if !project
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("El nombre del proyecto solo admite minúsculas, números y guiones".into());
    }
    let account = input.account_id.trim();
    if account.len() != 32 || !account.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("El Account ID de Cloudflare tiene 32 caracteres hexadecimales".into());
    }
    let token = input.api_token.trim();
    if token.is_empty() {
        let saved = load(root);
        if saved.api_token.trim().is_empty() {
            return Err("Escribe el API Token de Cloudflare (permiso Pages: Edit)".into());
        }
    }
    let mut store = load(root);
    store.account_id = account.to_string();
    store.project = project;
    store.title = input.title.trim().chars().take(60).collect();
    let domain = input
        .domain
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    if domain != store.domain {
        store.domain_ok = false;
    }
    store.domain = domain;
    if !token.is_empty() {
        store.api_token = token.to_string();
    }
    save(root, &store)?;
    Ok(status(root))
}

// --- names and markup -------------------------------------------------------

/// Folds a name into an address piece: lowercase ASCII, single hyphens.
pub fn slugify(raw: &str) -> String {
    let mut folded = String::new();
    for ch in raw.chars() {
        let low = ch.to_lowercase().next().unwrap_or(ch);
        let mapped = match low {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c if c.is_ascii_alphanumeric() => c,
            _ => '-',
        };
        folded.push(mapped);
    }
    let pieces: Vec<&str> = folded
        .trim_matches('-')
        .split('-')
        .filter(|piece| !piece.is_empty())
        .collect();
    let joined = pieces.join("-");
    let short: String = joined.chars().take(48).collect();
    short.trim_matches('-').to_string()
}

fn esc(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// `https://` link without a trailing slash, for canonical tags.
fn absolute(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}

// --- one sticker as the site carries it -------------------------------------

struct Entry<'a> {
    sticker: &'a db::Sticker,
    slug: String,
    series_slug: String,
    /// `/img/<id>.webp`, or empty when the artwork could not be read.
    img: String,
}

impl Entry<'_> {
    fn url(&self) -> String {
        format!("/stickers/{}/", self.slug)
    }

    fn series_url(&self) -> String {
        format!("/series/{}/", self.series_slug)
    }

    fn measures(&self) -> String {
        format!(
            "{:.0} × {:.0} mm",
            self.sticker.width_mm.round(),
            self.sticker.height_mm.round()
        )
    }
}

// --- tiny images ------------------------------------------------------------

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// Builds (once) the 320 px WebP the site serves, cached under `thumbs/tiny`.
fn tiny_thumb(root: &Path, sticker: &db::Sticker) -> Result<PathBuf, String> {
    let cache = root.join("thumbs").join("tiny");
    fs::create_dir_all(&cache)
        .map_err(|e| format!("No se pudo preparar la caché de imágenes: {e}"))?;
    let dest = cache.join(format!("{}.webp", sticker.id));
    let artwork = root.join("files").join(&sticker.file_name);
    let source = if artwork.is_file() {
        artwork
    } else if !sticker.thumb_path.is_empty() && Path::new(&sticker.thumb_path).is_file() {
        PathBuf::from(&sticker.thumb_path)
    } else {
        return Err("La imagen ya no está en la biblioteca".into());
    };

    // A file older than the artwork is rebuilt; anything else is reused, so a
    // re-deploy of a big library costs a copy, not a re-encode.
    if dest.is_file() {
        if let (Some(built), Some(origin)) = (modified(&dest), modified(&source)) {
            if built >= origin {
                return Ok(dest);
            }
        }
    }

    let img = image::open(&source).map_err(|e| format!("No se pudo leer la imagen: {e}"))?;
    let (width, height) = (img.width(), img.height());
    let small = if width > TINY_PX || height > TINY_PX {
        img.thumbnail(TINY_PX, TINY_PX)
    } else {
        img
    };
    let rgba = small.to_rgba8();
    let encoder = webp::Encoder::from_rgba(rgba.as_raw(), rgba.width(), rgba.height());
    let memory = encoder.encode(TINY_QUALITY);
    fs::write(&dest, &memory[..]).map_err(|e| format!("No se pudo escribir la miniatura: {e}"))?;
    Ok(dest)
}

// --- the site ---------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub dir: String,
    pub pages: usize,
    pub stickers: usize,
    pub images: usize,
    pub bytes: u64,
}

/// Writes the whole site into `<library>/site`. The folder is rebuilt from
/// scratch on every publish, so a deleted sticker disappears from the web too.
pub fn build(root: &Path, store: &Store, stickers: &[db::Sticker]) -> Result<BuildReport, String> {
    let dir = root.join(SITE_DIR);
    if dir.exists() {
        fs::remove_dir_all(&dir)
            .map_err(|e| format!("No se pudo limpiar el sitio anterior: {e}"))?;
    }
    fs::create_dir_all(dir.join("assets"))
        .and_then(|_| fs::create_dir_all(dir.join("img")))
        .and_then(|_| fs::create_dir_all(dir.join("data")))
        .map_err(|e| format!("No se pudo preparar la carpeta del sitio: {e}"))?;

    let base = site_url(store);
    let title = if store.title.trim().is_empty() {
        "Mis stickers".to_string()
    } else {
        store.title.trim().to_string()
    };

    // Slugs are stable per sticker (the id tail never changes), and unique even
    // when two stickers share a name.
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    let mut entries: Vec<Entry<'_>> = Vec::with_capacity(stickers.len());
    let mut images = 0usize;
    for sticker in stickers {
        let stem = slugify(&sticker.name);
        let tail: String = sticker.id.chars().filter(|c| c.is_ascii_alphanumeric()).take(6).collect();
        let base_slug = if stem.is_empty() {
            format!("sticker-{tail}")
        } else {
            format!("{stem}-{tail}")
        };
        let seen = used.entry(base_slug.clone()).or_insert(0);
        *seen += 1;
        let slug = if *seen == 1 {
            base_slug
        } else {
            format!("{base_slug}-{}", *seen)
        };
        let serie = sticker.serie.trim();
        let series_slug = if serie.is_empty() {
            "sin-serie".to_string()
        } else {
            let value = slugify(serie);
            if value.is_empty() {
                "sin-serie".to_string()
            } else {
                value
            }
        };
        let img = match tiny_thumb(root, sticker) {
            Ok(path) => {
                let name = format!("{}.webp", sticker.id);
                fs::copy(&path, dir.join("img").join(&name))
                    .map_err(|e| format!("No se pudo copiar la miniatura: {e}"))?;
                images += 1;
                format!("/img/{name}")
            }
            Err(message) => {
                log::warn!("sin imagen para publicar ({}): {message}", sticker.name);
                String::new()
            }
        };
        entries.push(Entry {
            sticker,
            slug,
            series_slug,
            img,
        });
    }

    let mut pages = 0usize;
    let mut write = |path: &str, html: String| -> Result<(), String> {
        let target = dir.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("No se pudo preparar {path}: {e}"))?;
        }
        fs::write(&target, html).map_err(|e| format!("No se pudo escribir {path}: {e}"))?;
        pages += 1;
        Ok(())
    };

    // Home.
    let mut featured: Vec<&Entry> = entries.iter().collect();
    featured.sort_by(|a, b| b.sticker.created_at.cmp(&a.sticker.created_at));
    featured.truncate(12);
    let mut series: BTreeMap<String, (String, Vec<&Entry>)> = BTreeMap::new();
    for entry in &entries {
        let key = entry.series_slug.clone();
        series
            .entry(key)
            .or_insert_with(|| (entry.sticker.serie.trim().to_string(), Vec::new()))
            .1
            .push(entry);
    }
    // The biggest groups first: the series the catalogue is really about.
    let mut series_list: Vec<(&String, &String, &Vec<&Entry>)> = series
        .iter()
        .map(|(slug, (name, items))| (slug, name, items))
        .collect();
    series_list.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.0.cmp(b.0)));

    let series_chips: String = series_list
        .iter()
        .take(10)
        .map(|(slug, name, items)| {
            format!(
                "<a class=\"chip\" href=\"/series/{}/\">{} <span>{}</span></a>",
                esc(slug),
                esc(if name.is_empty() { "Sin serie" } else { name }),
                items.len()
            )
        })
        .collect();

    let home_cards: String = featured.iter().map(|entry| card(entry)).collect();
    let home = shell(
        &format!("{title} · stickers para imprimir"),
        &format!(
            "Catálogo de {} stickers: busca por nombre, serie o etiqueta y arma tu grupo para pedir una hoja.",
            entries.len()
        ),
        &absolute(&base, "/"),
        &title,
        &format!(
            "<section class=\"hero\"><p class=\"kicker\">Catálogo</p>\
             <h1>{title}</h1>\
             <p class=\"lead\">{n} stickers listos para imprimir. Arma un grupo con el carrito y comparte su enlace.</p>\
             <p class=\"hero-actions\"><a class=\"btn primary\" href=\"/stickers/\">Ver todos</a>\
             <a class=\"btn\" href=\"/mis-stickers/\">Mis stickers</a></p></section>\
             <section><div class=\"section-head\"><h2>Series</h2><a class=\"link\" href=\"/stickers/\">Todo el catálogo</a></div>\
             <div class=\"chips\">{chips}</div></section>\
             <section><div class=\"section-head\"><h2>Recién añadidos</h2></div>\
             <div class=\"grid\">{cards}</div></section>",
            title = esc(&title),
            n = entries.len(),
            chips = series_chips,
            cards = home_cards
        ),
        &home_ld(&base, &title),
    );
    write("index.html", home)?;

    // Sticker index + search.
    let all_cards: String = entries.iter().map(|entry| card(entry)).collect();
    let search = shell(
        &format!("Todos los stickers · {title}"),
        &format!("Los {} stickers del catálogo, con buscador por nombre, serie y etiqueta.", entries.len()),
        &absolute(&base, "/stickers/"),
        &title,
        &format!(
            "<section class=\"section-head\"><h1>Stickers</h1><span class=\"muted\">{n}</span></section>\
             <form class=\"searchbar\" role=\"search\" action=\"/stickers/\" method=\"get\">\
             <input id=\"search\" name=\"q\" type=\"search\" placeholder=\"Busca un personaje, una serie o una etiqueta\" autocomplete=\"off\">\
             </form>\
             <p class=\"muted small\" id=\"search-count\"></p>\
             <div class=\"grid\" id=\"catalog\">{cards}</div>\
             <p class=\"empty\" id=\"search-empty\" hidden>No hay stickers que coincidan.</p>",
            n = entries.len(),
            cards = all_cards
        ),
        "",
    );
    write("stickers/index.html", search)?;

    // One page per sticker.
    for entry in &entries {
        write(&format!("stickers/{}/index.html", entry.slug), sticker_page(entry, &base, &title, &entries))?;
    }

    // One page per series: the groups the catalogue is organised in.
    for (slug, (name, items)) in &series {
        let label = if name.trim().is_empty() {
            "Sin serie".to_string()
        } else {
            name.clone()
        };
        let cards: String = items.iter().map(|entry| card(entry)).collect();
        let html = shell(
            &format!("{} · {title}", label),
            &format!("{} stickers de {}.", items.len(), label),
            &absolute(&base, &format!("/series/{slug}/")),
            &title,
            &format!(
                "<nav class=\"crumbs\"><a href=\"/\">Inicio</a> / <a href=\"/stickers/\">Stickers</a> / {label}</nav>\
                 <section class=\"section-head\"><h1>{label}</h1><span class=\"muted\">{n} stickers</span></section>\
                 <div class=\"grid\">{cards}</div>",
                label = esc(&label),
                n = items.len(),
                cards = cards
            ),
            &breadcrumb_ld(&base, &label, &format!("/series/{slug}/")),
        );
        write(&format!("series/{slug}/index.html"), html)?;
    }

    // "My stickers": the series groups plus the groups this browser built.
    let group_cards: String = series_list
        .iter()
        .map(|(slug, name, items)| {
            format!(
                "<a class=\"group-card\" href=\"/series/{}/\">\
                 <span class=\"group-name\">{}</span>\
                 <span class=\"group-count\">{} stickers</span>\
                 <span class=\"group-go\">Ver grupo →</span></a>",
                esc(slug),
                esc(if name.is_empty() { "Sin serie" } else { name }),
                items.len()
            )
        })
        .collect();
    let mine = shell(
        &format!("Mis stickers · {title}"),
        "Los grupos de stickers publicados y los grupos que armaste con el carrito.",
        &absolute(&base, "/mis-stickers/"),
        &title,
        &format!(
            "<section class=\"section-head\"><h1>Mis stickers</h1></section>\
             <p class=\"lead\">El catálogo agrupado por serie. Para pedir una hoja, arma un grupo con el carrito y comparte su enlace.</p>\
             <div class=\"groups\">{cards}</div>\
             <section class=\"block\">\
             <div class=\"section-head\"><h2>Tus grupos</h2><a class=\"link\" href=\"/stickers/\">Crear otro</a></div>\
             <div id=\"saved-groups\" class=\"saved-groups\"></div>\
             <p class=\"muted small\" id=\"saved-groups-empty\">Todavía no hay grupos guardados en este navegador. Añade stickers al carrito y crea el enlace.</p>\
             </section>",
            cards = group_cards
        ),
        "",
    );
    write("mis-stickers/index.html", mine)?;

    // The order page: one static page, the order travels in the query.
    let order = shell(
        &format!("Grupo de stickers · {title}"),
        "Grupo de stickers con cantidades, listo para compartir y convertir en hoja de impresión.",
        &absolute(&base, "/grupo/"),
        &title,
        "<section class=\"section-head\"><h1>Grupo de stickers</h1></section>\
         <div id=\"order\" class=\"order\"><p class=\"muted\">Cargando el grupo…</p></div>\
         <noscript><p class=\"notice\">Este enlace necesita JavaScript para mostrar el grupo.</p></noscript>",
        "",
    );
    write("grupo/index.html", order)?;

    // 404 + infrastructure files.
    let missing = shell(
        &format!("No encontrado · {title}"),
        "Esa página no existe.",
        &absolute(&base, "/404.html"),
        &title,
        "<section class=\"hero\"><p class=\"kicker\">404</p><h1>Esa página no existe</h1>\
         <p class=\"lead\">Puede que el sticker se haya retirado del catálogo.</p>\
         <p class=\"hero-actions\"><a class=\"btn primary\" href=\"/stickers/\">Ver los stickers</a></p></section>",
        "",
    );
    write("404.html", missing)?;

            fs::write(dir.join("assets/site.css"), SITE_CSS).map_err(|e| e.to_string())?;
    fs::write(dir.join("assets/site.js"), SITE_JS).map_err(|e| e.to_string())?;
    fs::write(dir.join("favicon.svg"), FAVICON).map_err(|e| e.to_string())?;
    fs::write(
        dir.join("_headers"),
        "/img/*\n  Cache-Control: public, max-age=604800, immutable\n/assets/*\n  Cache-Control: public, max-age=3600\n",
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        dir.join("robots.txt"),
        format!("User-agent: *\nAllow: /\nSitemap: {}/sitemap.xml\n", base.trim_end_matches('/')),
    )
    .map_err(|e| e.to_string())?;

    let catalog = serde_json::json!({
        "title": title,
        "baseUrl": base,
        "series": series_list.iter().map(|(slug, name, items)| serde_json::json!({
            "id": slug,
            "name": if name.trim().is_empty() { "Sin serie".to_string() } else { name.to_string() },
            "count": items.len(),
        })).collect::<Vec<_>>(),
        "stickers": entries.iter().map(|entry| serde_json::json!({
            "id": entry.sticker.id,
            "slug": entry.slug,
            "name": entry.sticker.name,
            "serie": entry.sticker.serie,
            "serieSlug": entry.series_slug,
            "tipo": entry.sticker.tipo,
            "tags": entry.sticker.tags,
            "img": entry.img,
            "url": entry.url(),
            "seriesUrl": entry.series_url(),
            "widthMm": entry.sticker.width_mm,
            "heightMm": entry.sticker.height_mm,
        })).collect::<Vec<_>>(),
    });
    fs::write(
        dir.join("data/catalog.json"),
        serde_json::to_vec(&catalog).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let mut urls = vec!["/".to_string(), "/stickers/".to_string(), "/mis-stickers/".to_string()];
    for entry in &entries {
        urls.push(entry.url());
    }
    for (slug, _) in &series {
        urls.push(format!("/series/{slug}/"));
    }
    let today = civil_date();
    let sitemap = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{}</urlset>\n",
        urls.iter()
            .map(|path| format!(
                "  <url><loc>{}</loc><lastmod>{today}</lastmod></url>\n",
                esc(&absolute(&base, path))
            ))
            .collect::<String>()
    );
    fs::write(dir.join("sitemap.xml"), sitemap).map_err(|e| e.to_string())?;

    let bytes = dir_size(&dir);
    Ok(BuildReport {
        dir: dir.to_string_lossy().to_string(),
        pages,
        stickers: entries.len(),
        images,
        bytes,
    })
}

fn civil_date() -> String {
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| (elapsed.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    // Howard Hinnant's civil_from_days, the same conversion db.rs uses.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}")
}

fn card(entry: &Entry) -> String {
    let name = esc(&entry.sticker.name);
    let search = esc(&format!(
        "{} {} {}",
        entry.sticker.name,
        entry.sticker.serie,
        entry.sticker.tags.join(" ")
    ));
    let serie = if entry.sticker.serie.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<a class=\"meta-link\" href=\"{}\">{}</a>",
            esc(&entry.series_url()),
            esc(entry.sticker.serie.trim())
        )
    };
    let media = if entry.img.is_empty() {
        "<div class=\"no-img\">Sin imagen</div>".to_string()
    } else {
        format!(
            "<img src=\"{}\" alt=\"{name}\" loading=\"lazy\" width=\"320\" height=\"320\">",
            esc(&entry.img)
        )
    };
    format!(
        "<article class=\"card\" data-search=\"{search}\">\
         <a class=\"card-media\" href=\"{url}\">{media}</a>\
         <div class=\"card-body\"><h3><a href=\"{url}\">{name}</a></h3>\
         <p class=\"meta\">{serie}</p>\
         <div class=\"card-foot\"><span class=\"muted small\">{measures}</span>\
         <button class=\"btn add\" type=\"button\" data-add=\"{id}\" data-name=\"{name}\">Añadir</button></div></div></article>",
        search = search,
        url = esc(&entry.url()),
        media = media,
        name = name,
        serie = serie,
        measures = entry.measures(),
        id = esc(&entry.sticker.id)
    )
}

fn sticker_page(entry: &Entry, base: &str, site_title: &str, all: &[Entry]) -> String {
    let name = esc(&entry.sticker.name);
    let description = if entry.sticker.serie.trim().is_empty() {
        format!("{} · sticker para imprimir · {}", entry.sticker.name, entry.measures())
    } else {
        format!(
            "{} · sticker de {} · {}",
            entry.sticker.name,
            entry.sticker.serie.trim(),
            entry.measures()
        )
    };
    let media = if entry.img.is_empty() {
        "<div class=\"no-img large\">Sin imagen</div>".to_string()
    } else {
        format!(
            "<img class=\"detail-img\" src=\"{}\" alt=\"{name}\" width=\"320\" height=\"320\">",
            esc(&entry.img)
        )
    };
    let serie_link = if entry.sticker.serie.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<a href=\"{}\">{}</a>",
            esc(&entry.series_url()),
            esc(entry.sticker.serie.trim())
        )
    };
    let tags: String = entry
        .sticker
        .tags
        .iter()
        .map(|tag| format!("<span class=\"tag\">{}</span>", esc(tag)))
        .collect();
    let related: String = all
        .iter()
        .filter(|other| {
            other.sticker.id != entry.sticker.id && other.series_slug == entry.series_slug
        })
        .take(8)
        .map(|other| card(other))
        .collect();
    let related_block = if related.is_empty() {
        String::new()
    } else {
        format!(
            "<section><div class=\"section-head\"><h2>Más de {}</h2></div><div class=\"grid\">{related}</div></section>",
            esc(entry.sticker.serie.trim())
        )
    };
    let crumbs = format!(
        "<nav class=\"crumbs\"><a href=\"/\">Inicio</a> / <a href=\"/stickers/\">Stickers</a>{} / {name}</nav>",
        if entry.sticker.serie.trim().is_empty() {
            String::new()
        } else {
            format!(" / <a href=\"{}\">{}</a>", esc(&entry.series_url()), esc(entry.sticker.serie.trim()))
        }
    );
    let body = format!(
        "{crumbs}\
         <article class=\"detail\">\
         <div class=\"detail-media\">{media}</div>\
         <div class=\"detail-info\"><p class=\"kicker\">Sticker</p><h1>{name}</h1>\
         <p class=\"meta\">{serie_link}</p>\
         <dl class=\"facts\"><div><dt>Medidas</dt><dd>{measures}</dd></div>\
         <div><dt>Serie</dt><dd>{serie_text}</dd></div>\
         <div><dt>Tipo</dt><dd>{tipo}</dd></div></dl>\
         <div class=\"tags\">{tags}</div>\
         <div class=\"buy\"><label for=\"qty\">Copias</label>\
         <input id=\"qty\" type=\"number\" min=\"1\" max=\"200\" value=\"1\" inputmode=\"numeric\">\
         <button class=\"btn primary\" type=\"button\" data-add=\"{id}\" data-add-qty=\"qty\" data-name=\"{name}\">Añadir al carrito</button></div>\
         <p class=\"muted small\">Al crear el grupo obtienes un enlace con los stickers y sus cantidades; pégalo en la app para generar la hoja.</p>\
         </div></article>{related_block}",
        crumbs = crumbs,
        media = media,
        name = name,
        serie_link = serie_link,
        measures = entry.measures(),
        serie_text = if entry.sticker.serie.trim().is_empty() {
            "—".to_string()
        } else {
            esc(entry.sticker.serie.trim())
        },
        tipo = if entry.sticker.tipo.trim().is_empty() {
            "—".to_string()
        } else {
            esc(entry.sticker.tipo.trim())
        },
        tags = tags,
        id = esc(&entry.sticker.id),
        related_block = related_block
    );
    let og = if entry.img.is_empty() {
        String::new()
    } else {
        format!(
            "<meta property=\"og:image\" content=\"{}\">",
            esc(&absolute(base, &entry.img))
        )
    };
    shell(
        &format!("{} · {}", entry.sticker.name, site_title),
        &description,
        &absolute(base, &entry.url()),
        site_title,
        &body,
        &format!("{og}{}", work_ld(base, entry, &description)),
    )
}

fn home_ld(base: &str, title: &str) -> String {
    format!(
        "<script type=\"application/ld+json\">{}</script>",
        serde_json::json!({
            "@context": "https://schema.org",
            "@type": "WebSite",
            "name": title,
            "url": absolute(base, "/"),
            "potentialAction": {
                "@type": "SearchAction",
                "target": format!("{}/stickers/?q={{search_term_string}}", base.trim_end_matches('/')),
                "query-input": "required name=search_term_string"
            }
        })
    )
}

fn breadcrumb_ld(base: &str, name: &str, path: &str) -> String {
    format!(
        "<script type=\"application/ld+json\">{}</script>",
        serde_json::json!({
            "@context": "https://schema.org",
            "@type": "BreadcrumbList",
            "itemListElement": [
                {"@type": "ListItem", "position": 1, "name": "Inicio", "item": absolute(base, "/")},
                {"@type": "ListItem", "position": 2, "name": "Stickers", "item": absolute(base, "/stickers/")},
                {"@type": "ListItem", "position": 3, "name": name, "item": absolute(base, path)}
            ]
        })
    )
}

fn work_ld(base: &str, entry: &Entry, description: &str) -> String {
    let image = if entry.img.is_empty() {
        String::new()
    } else {
        absolute(base, &entry.img)
    };
    format!(
        "<script type=\"application/ld+json\">{}</script>",
        serde_json::json!({
            "@context": "https://schema.org",
            "@type": "CreativeWork",
            "name": entry.sticker.name,
            "description": description,
            "image": image,
            "url": absolute(base, &entry.url()),
            "keywords": entry.sticker.tags.join(", "),
            "isPartOf": if entry.sticker.serie.trim().is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::json!({
                    "@type": "CollectionPage",
                    "name": entry.sticker.serie,
                    "url": absolute(base, &entry.series_url())
                })
            }
        })
    )
}

fn shell(
    title: &str,
    description: &str,
    canonical: &str,
    site_title: &str,
    body: &str,
    extra_head: &str,
) -> String {
    format!(
        "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>{title}</title>\
<meta name=\"description\" content=\"{description}\">\
<link rel=\"canonical\" href=\"{canonical}\">\
<meta property=\"og:type\" content=\"website\">\
<meta property=\"og:title\" content=\"{title}\">\
<meta property=\"og:description\" content=\"{description}\">\
<meta property=\"og:url\" content=\"{canonical}\">\
<meta name=\"twitter:card\" content=\"summary_large_image\">\
<link rel=\"icon\" href=\"/favicon.svg\" type=\"image/svg+xml\">\
<link rel=\"stylesheet\" href=\"/assets/site.css\">\
{extra_head}</head><body>\
<header class=\"top\"><div class=\"wrap top-inner\">\
<a class=\"brand\" href=\"/\">{brand}</a>\
<nav class=\"nav\"><a href=\"/stickers/\">Stickers</a><a href=\"/mis-stickers/\">Mis stickers</a></nav>\
</div></header>\
<main class=\"wrap\">{body}</main>\
<footer class=\"foot\"><div class=\"wrap\"><p>{brand} · hecho con Sticker Nesting Studio</p>\
<p class=\"muted small\">Los enlaces de grupo llevan los stickers y sus cantidades; la app los convierte en hoja de impresión.</p></div></footer>\
<div id=\"cart-panel\" class=\"cart-panel\" hidden>\
<div class=\"cart-head\"><strong>Carrito</strong><button type=\"button\" class=\"icon\" data-cart-close aria-label=\"Cerrar\">✕</button></div>\
<div id=\"cart-items\" class=\"cart-items\"></div>\
<a id=\"cart-group\" class=\"btn primary wide\" href=\"/grupo/\">Crear enlace del grupo</a>\
<p class=\"muted small\">El enlace guarda los stickers y cuántos de cada uno.</p>\
</div>\
<button type=\"button\" id=\"cart-fab\" class=\"cart-fab\">Carrito <span id=\"cart-count\">0</span></button>\
<script src=\"/assets/site.js\" defer></script>\
</body></html>",
        title = esc(title),
        description = esc(description),
        canonical = esc(canonical),
        extra_head = extra_head,
        brand = esc(site_title),
        body = body
    )
}

fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            total += dir_size(&entry.path());
        } else {
            total += meta.len();
        }
    }
    total
}

// --- the order link ---------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderItem {
    pub sticker_id: String,
    pub name: String,
    pub qty: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderDraft {
    pub items: Vec<OrderItem>,
    /// Ids the link mentions that this library no longer has.
    pub missing: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Payload {
    #[serde(default)]
    #[allow(dead_code)]
    v: u32,
    #[serde(default)]
    i: Vec<(String, i64)>,
}

/// Pulls the base64 payload out of a group link, or reads a bare payload.
fn payload_of(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    for marker in ["d=", "?d=", "&d="] {
        if let Some(index) = trimmed.find(marker) {
            let rest = &trimmed[index + marker.len()..];
            let value: String = rest
                .chars()
                .take_while(|c| *c != '&' && *c != '#' && *c != ' ')
                .collect();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    // A pasted payload is accepted as it is when it looks like one.
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '=')
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn decode_base64(value: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(value)
        .or_else(|_| URL_SAFE.decode(value))
        .or_else(|_| STANDARD.decode(value))
        .ok()
}

/// Reads the order a group link carries: `{ "v": 1, "i": [[id, qty], ...] }`.
pub fn decode_order(text: &str) -> Result<Vec<(String, i64)>, String> {
    let payload = payload_of(text).ok_or_else(|| {
        "Ese enlace no lleva un grupo: pega el enlace completo de «/grupo/»".to_string()
    })?;
    let bytes = decode_base64(&payload)
        .ok_or_else(|| "El enlace del grupo está incompleto o dañado".to_string())?;
    let parsed: Payload = serde_json::from_slice(&bytes)
        .map_err(|_| "El enlace del grupo no tiene un pedido válido".to_string())?;
    if parsed.i.is_empty() {
        return Err("El grupo está vacío: no lleva ningún sticker".into());
    }
    let mut items: Vec<(String, i64)> = Vec::new();
    for (id, qty) in parsed.i {
        if id.trim().is_empty() {
            continue;
        }
        let qty = qty.clamp(1, MAX_QTY);
        match items.iter_mut().find(|(known, _)| known == &id) {
            Some(found) => found.1 = (found.1 + qty).min(MAX_QTY),
            None => items.push((id, qty)),
        }
    }
    Ok(items)
}

/// Matches the link against the library, so the app only offers real stickers.
pub fn order_from(stickers: &[db::Sticker], text: &str) -> Result<OrderDraft, String> {
    let wanted = decode_order(text)?;
    let mut items = Vec::new();
    let mut missing = Vec::new();
    for (id, qty) in wanted {
        match stickers.iter().find(|sticker| sticker.id == id) {
            Some(sticker) => items.push(OrderItem {
                sticker_id: sticker.id.clone(),
                name: sticker.name.clone(),
                qty,
            }),
            None => missing.push(id),
        }
    }
    if items.is_empty() {
        return Err("Ninguno de los stickers del enlace está en esta biblioteca".into());
    }
    Ok(OrderDraft { items, missing })
}

// --- publishing -------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeployReport {
    pub url: String,
    pub deployment_id: String,
    pub pages: usize,
    pub stickers: usize,
    pub images: usize,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainReport {
    pub status: String,
    pub message: String,
    pub site_url: String,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("No se pudo preparar la conexión: {e}"))
}

async fn api_error(response: reqwest::Response) -> String {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let message = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| {
            value
                .get("errors")?
                .as_array()?
                .first()?
                .get("message")?
                .as_str()
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.chars().take(300).collect());
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        format!(
            "Cloudflare rechazó el token ({status}). Debe tener permiso «Cloudflare Pages: Edit» sobre la cuenta."
        )
    } else {
        format!("Cloudflare respondió {status}: {message}")
    }
}

async fn ensure_project(client: &reqwest::Client, store: &Store) -> Result<(), String> {
    let url = format!(
        "{API}/accounts/{}/pages/projects/{}",
        store.account_id, store.project
    );
    let response = client
        .get(&url)
        .bearer_auth(&store.api_token)
        .send()
        .await
        .map_err(|e| format!("No se pudo hablar con Cloudflare: {e}"))?;
    if response.status().is_success() {
        return Ok(());
    }
    if response.status() != reqwest::StatusCode::NOT_FOUND {
        return Err(api_error(response).await);
    }
    let created = client
        .post(format!(
            "{API}/accounts/{}/pages/projects",
            store.account_id
        ))
        .bearer_auth(&store.api_token)
        .json(&serde_json::json!({
            "name": store.project,
            "production_branch": "main",
        }))
        .send()
        .await
        .map_err(|e| format!("No se pudo crear el proyecto: {e}"))?;
    if created.status().is_success() {
        Ok(())
    } else {
        Err(api_error(created).await)
    }
}

fn collect_files(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, base, out);
        } else if let Ok(relative) = path.strip_prefix(base) {
            let name = relative.to_string_lossy().replace('\\', "/");
            if !name.is_empty() {
                out.push((name, path));
            }
        }
    }
}

/// Guesses a content type from the file extension, for the asset upload metadata.
fn content_type(name: &str) -> &'static str {
    match Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Asks Cloudflare which of these hashes its store still does not have.
async fn missing_hashes(
    client: &reqwest::Client,
    jwt: &str,
    hashes: &[String],
) -> Result<Vec<String>, String> {
    let response = client
        .post(format!("{API}/pages/assets/check-missing"))
        .bearer_auth(jwt)
        .json(&serde_json::json!({ "hashes": hashes }))
        .send()
        .await
        .map_err(|e| format!("No se pudo comprobar los archivos ya subidos: {e}"))?;
    if !response.status().is_success() {
        return Err(api_error(response).await);
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Cloudflare devolvió una respuesta ilegible: {e}"))?;
    Ok(body
        .get("result")
        .and_then(|value| value.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}

/// Uploads these files in chunks (max ~40 files / 8 MB per request).
async fn upload_files(
    client: &reqwest::Client,
    jwt: &str,
    to_upload: &[(String, PathBuf, String)],
) -> Result<(), String> {
    let mut i = 0usize;
    while i < to_upload.len() {
        let mut chunk_entries: Vec<(String, PathBuf, String)> = Vec::new();
        let mut chunk_bytes: usize = 0;
        while i < to_upload.len() && chunk_entries.len() < 40 {
            let (name, path, _hash) = &to_upload[i];
            let size = fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
            if !chunk_entries.is_empty() && chunk_bytes + size > 8 * 1024 * 1024 {
                break;
            }
            chunk_entries.push((name.clone(), path.clone(), _hash.clone()));
            chunk_bytes += size;
            i += 1;
        }
        let mut payload = Vec::new();
        for (name, path, hash) in &chunk_entries {
            let bytes = fs::read(path).map_err(|e| format!("No se pudo leer {name}: {e}"))?;
            let ct = content_type(name);
            payload.push(serde_json::json!({
                "key": hash,
                "value": STANDARD.encode(&bytes),
                "metadata": { "contentType": ct },
                "base64": true
            }));
        }
        if payload.is_empty() {
            continue;
        }
        let resp = client
            .post(format!("{API}/pages/assets/upload"))
            .bearer_auth(jwt)
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("No se pudo subir un lote de archivos: {e}"))?;
        if !resp.status().is_success() {
            return Err(api_error(resp).await);
        }
    }
    Ok(())
}

/// Marks the hashes as uploaded and returns the ones Cloudflare still misses.
async fn confirm_and_check(
    client: &reqwest::Client,
    jwt: &str,
    hashes: &[String],
) -> Result<Vec<String>, String> {
    let response = client
        .post(format!("{API}/pages/assets/upsert-hashes"))
        .bearer_auth(jwt)
        .json(&serde_json::json!({ "hashes": hashes }))
        .send()
        .await
        .map_err(|e| format!("No se pudo confirmar los archivos subidos: {e}"))?;
    if !response.status().is_success() {
        return Err(api_error(response).await);
    }
    missing_hashes(client, jwt, hashes).await
}

/// Builds the site and uploads it to Cloudflare Pages (Direct Upload). Pages
/// keeps every file it already has by hash, so a re-deploy only stores the new
/// stickers and the pages that mention them.
pub async fn deploy(root: &Path, store: &mut Store, stickers: &[db::Sticker]) -> Result<DeployReport, String> {
    if store.api_token.trim().is_empty() {
        return Err("Falta el API Token de Cloudflare en Ajustes".into());
    }
    let built = build(root, store, stickers)?;
    let dir = PathBuf::from(&built.dir);
    let client = client()?;
    ensure_project(&client, store).await?;

    let mut files = Vec::new();
    collect_files(&dir, &dir, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));

    // Compute the Cloudflare hash (BLAKE3 of base64(contents)+extension) for
    // every file and build the manifest mapping `/path -> hash`.
    let mut manifest = serde_json::Map::new();
    let mut file_info: Vec<(String, PathBuf, String)> = Vec::new();
    let mut seen_hashes: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (name, path) in &files {
        let bytes = fs::read(path).map_err(|e| format!("No se pudo leer {name}: {e}"))?;
        let extension = Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("");
        let base64_contents = STANDARD.encode(&bytes);
        let hash_input = format!("{}{}", base64_contents, extension);
        let hash = blake3::hash(hash_input.as_bytes());
        let hash = hash.to_hex().to_string()[..32].to_string();
        manifest.insert(format!("/{name}"), serde_json::Value::String(hash.clone()));
        if seen_hashes.insert(hash.clone()) {
            file_info.push((name.clone(), path.clone(), hash));
        }
    }

    // --- Upload assets the wrangler way -----------------------------------
    // 1. Short-lived upload token.
    let upload_token_resp = client
        .get(format!(
            "{API}/accounts/{}/pages/projects/{}/upload-token",
            store.account_id, store.project
        ))
        .bearer_auth(&store.api_token)
        .send()
        .await
        .map_err(|e| format!("No se pudo pedir el token de subida: {e}"))?;
    if !upload_token_resp.status().is_success() {
        return Err(api_error(upload_token_resp).await);
    }
    let upload_token_body: serde_json::Value = upload_token_resp
        .json()
        .await
        .map_err(|e| format!("Cloudflare devolvió una respuesta ilegible: {e}"))?;
    let jwt = upload_token_body
        .get("result")
        .and_then(|r| r.get("jwt"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Cloudflare no devolvió el token de subida".to_string())?
        .to_string();

    // 2. Which hashes are missing on Cloudflare's side.
    let unique_hashes: Vec<String> = seen_hashes.iter().cloned().collect();
    let missing: std::collections::BTreeSet<String> =
        missing_hashes(&client, &jwt, &unique_hashes)
            .await?
            .into_iter()
            .collect();

    // 3. Upload missing files.
    let to_upload: Vec<(String, PathBuf, String)> = file_info
        .iter()
        .filter(|(_, _, h)| missing.contains(h))
        .cloned()
        .collect();
    upload_files(&client, &jwt, &to_upload).await?;

    // 4. Confirm the hashes and check Cloudflare really kept every file: a
    // deployment that mentions a file Cloudflare does not have answers 500 on
    // every page. A half-finished upload must never become a deployment, so
    // what is still missing is uploaded once more and the deploy fails.
    let mut still = confirm_and_check(&client, &jwt, &unique_hashes).await?;
    if !still.is_empty() {
        let retry: Vec<(String, PathBuf, String)> = file_info
            .iter()
            .filter(|(_, _, hash)| still.iter().any(|missing| missing == hash))
            .cloned()
            .collect();
        upload_files(&client, &jwt, &retry).await?;
        still = confirm_and_check(&client, &jwt, &unique_hashes).await?;
    }
    if !still.is_empty() {
        return Err(format!(
            "Cloudflare no guardó {} de los {} archivos del sitio y el sitio no se actualizó; vuelve a intentarlo.",
            still.len(),
            unique_hashes.len()
        ));
    }

    // 5. Create the deployment (manifest only).
    let mut form = reqwest::multipart::Form::new();
    form = form.text("manifest", serde_json::to_string(&manifest).map_err(|e| e.to_string())?);
    let headers_path = dir.join("_headers");
    if headers_path.is_file() {
        if let Ok(content) = fs::read_to_string(&headers_path) {
            form = form.part(
                "_headers",
                reqwest::multipart::Part::text(content).file_name("_headers"),
            );
        }
    }
    let redirects_path = dir.join("_redirects");
    if redirects_path.is_file() {
        if let Ok(content) = fs::read_to_string(&redirects_path) {
            form = form.part(
                "_redirects",
                reqwest::multipart::Part::text(content).file_name("_redirects"),
            );
        }
    }

    let response = client
        .post(format!(
            "{API}/accounts/{}/pages/projects/{}/deployments",
            store.account_id, store.project
        ))
        .bearer_auth(&store.api_token)
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("No se pudo crear el despliegue: {e}"))?;
    if !response.status().is_success() {
        return Err(api_error(response).await);
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Cloudflare devolvió una respuesta ilegible: {e}"))?;
    let result = body.get("result").cloned().unwrap_or_default();
    let deployment_id = result
        .get("id")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    let deployment_url = result
        .get("url")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();

    let site = site_url(store);
    store.last_url = if site.is_empty() {
        deployment_url.clone()
    } else {
        site.clone()
    };
    store.last_at = now_ms();
    store.last_stickers = built.stickers;
    save(root, store)?;

    // Un dominio guardado como conectado puede haber dejado de estarlo (o no
    // haberlo estado nunca): el deploy es el momento de comprobarlo, para que
    // la tarjeta no siga ofreciendo una dirección que no existe.
    if store.domain_ok && !store.domain.trim().is_empty() {
        if let Ok(list) = attached_domains(&client, store).await {
            let active = list.iter().any(|(name, state)| {
                name.eq_ignore_ascii_case(store.domain.trim()) && state == "active"
            });
            if !active {
                store.domain_ok = false;
                store.last_url = site_url(store);
                save(root, store)?;
            }
        }
    }

    Ok(DeployReport {
        url: store.last_url.clone(),
        deployment_id,
        pages: built.pages,
        stickers: built.stickers,
        images: built.images,
        files: files.len(),
        bytes: built.bytes,
    })
}

/// A domain (zone) the token can see, so Settings can offer a list instead of
/// asking the user to type an address from memory.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Zone {
    pub id: String,
    pub name: String,
}

/// The zones (domains) of the account. Needs `Zone:Read` on the token; an old
/// token gets a message that says exactly that.
pub async fn zones(root: &Path) -> Result<Vec<Zone>, String> {
    let store = load(root);
    if store.api_token.trim().is_empty() {
        return Err("Conecta Cloudflare primero".into());
    }
    let client = client()?;
    let response = client
        .get(format!("{API}/zones?per_page=50&order=name&direction=asc"))
        .bearer_auth(&store.api_token)
        .send()
        .await
        .map_err(|e| format!("No se pudo leer tus dominios: {e}"))?;
    if !response.status().is_success() {
        if matches!(
            response.status(),
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(
                "Tu token no puede ver los dominios. Pulsa «Entrar en Cloudflare» otra vez y crea uno nuevo: ya incluye los permisos de zonas y DNS."
                    .into(),
            );
        }
        return Err(api_error(response).await);
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    Ok(body
        .get("result")
        .and_then(|value| value.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|zone| {
                    Some(Zone {
                        id: zone.get("id")?.as_str()?.to_string(),
                        name: zone.get("name")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Points `fqdn` at the Pages project: an existing CNAME is updated, a missing
/// one is created, proxied so Cloudflare serves the certificate.
async fn upsert_cname(
    client: &reqwest::Client,
    store: &Store,
    zone_id: &str,
    fqdn: &str,
) -> Result<(), String> {
    let target = format!("{}.pages.dev", store.project);
    let list = client
        .get(format!("{API}/zones/{zone_id}/dns_records?name={fqdn}"))
        .bearer_auth(&store.api_token)
        .send()
        .await
        .map_err(|e| format!("No se pudo leer el DNS: {e}"))?;
    let body: serde_json::Value = list.json().await.unwrap_or_default();
    let existing = body
        .get("result")
        .and_then(|value| value.as_array())
        .and_then(|records| records.first())
        .and_then(|record| record.get("id"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let payload = serde_json::json!({
        "type": "CNAME",
        "name": fqdn,
        "content": target,
        "proxied": true,
        "ttl": 1
    });
    let response = match existing {
        Some(id) => {
            client
                .patch(format!("{API}/zones/{zone_id}/dns_records/{id}"))
                .bearer_auth(&store.api_token)
                .json(&payload)
                .send()
                .await
        }
        None => {
            client
                .post(format!("{API}/zones/{zone_id}/dns_records"))
                .bearer_auth(&store.api_token)
                .json(&payload)
                .send()
                .await
        }
    }
    .map_err(|e| format!("No se pudo crear el CNAME: {e}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(api_error(response).await)
    }
}

/// The custom domains attached to the project, with Cloudflare's status for
/// each one. The project's own `pages.dev` address is not included.
async fn attached_domains(
    client: &reqwest::Client,
    store: &Store,
) -> Result<Vec<(String, String)>, String> {
    let response = client
        .get(format!(
            "{API}/accounts/{}/pages/projects/{}/domains?per_page=50",
            store.account_id, store.project
        ))
        .bearer_auth(&store.api_token)
        .send()
        .await
        .map_err(|e| format!("No se pudo leer los dominios del proyecto: {e}"))?;
    if !response.status().is_success() {
        return Err(api_error(response).await);
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    Ok(body
        .get("result")
        .and_then(|value| value.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|entry| {
                    let name = entry.get("name")?.as_str()?.to_string();
                    let status = entry
                        .get("status")
                        .and_then(|value| value.as_str())
                        .unwrap_or("pending")
                        .to_string();
                    Some((name, status))
                })
                .collect()
        })
        .unwrap_or_default())
}

/// One custom domain of the Pages project, as Settings lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Domain {
    pub name: String,
    pub status: String,
}

/// The domains already attached to the project: the ones Settings offers, so a
/// saved list never goes out of date with what Cloudflare really has.
pub async fn domains(store: &Store) -> Result<Vec<Domain>, String> {
    if store.api_token.trim().is_empty() {
        return Err("Conecta Cloudflare primero".into());
    }
    if store.project.trim().is_empty() {
        return Ok(Vec::new());
    }
    let client = client()?;
    Ok(attached_domains(&client, store)
        .await?
        .into_iter()
        .map(|(name, status)| Domain { name, status })
        .collect())
}

/// Picks one of the project's domains as the site address. Adding comes first,
/// so this never brings a new domain in: it only chooses between the ones the
/// project already has (an empty name goes back to `pages.dev`).
pub async fn use_domain(
    root: &Path,
    store: &mut Store,
    domain: &str,
) -> Result<DomainReport, String> {
    let domain = domain
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    if store.api_token.trim().is_empty() {
        return Err("Falta el API Token de Cloudflare en Ajustes".into());
    }
    if domain.is_empty() {
        store.domain.clear();
        store.domain_ok = false;
        store.last_url = site_url(store);
        save(root, store)?;
        return Ok(DomainReport {
            status: "pages".to_string(),
            message: format!(
                "El sitio usa https://{}.pages.dev.",
                store.project
            ),
            site_url: site_url(store),
        });
    }
    let client = client()?;
    ensure_project(&client, store).await?;
    let list = attached_domains(&client, store).await?;
    let state = list
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&domain))
        .map(|(_, state)| state.clone())
        .unwrap_or_default();
    if state.is_empty() {
        return Err(format!(
            "{domain} no está añadido a este proyecto. Añádelo primero con el botón «Añadir»."
        ));
    }
    store.domain = domain.clone();
    store.domain_ok = state == "active";
    store.last_url = site_url(store);
    save(root, store)?;
    let message = if state == "active" {
        format!("El sitio usa https://{domain}.")
    } else {
        format!(
            "{domain} aún no está activo ({state}); el sitio responde en https://{}.pages.dev hasta que Cloudflare lo active.",
            store.project
        )
    };
    Ok(DomainReport {
        status: state,
        message,
        site_url: site_url(store),
    })
}

/// Adds the custom domain to the Pages project and, when the zone is known,
/// creates the CNAME that points it at the project.
pub async fn set_domain(
    root: &Path,
    store: &mut Store,
    domain: &str,
    zone_id: &str,
) -> Result<DomainReport, String> {
    let domain = domain
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    if domain.is_empty() || !domain.contains('.') || domain.contains('/') {
        return Err("Escribe un dominio como stickers.mitienda.com".into());
    }
    if store.api_token.trim().is_empty() {
        return Err("Falta el API Token de Cloudflare en Ajustes".into());
    }
    let client = client()?;
    // A custom domain needs the project to exist first.
    ensure_project(&client, store).await?;
    let response = client
        .post(format!(
            "{API}/accounts/{}/pages/projects/{}/domains",
            store.account_id, store.project
        ))
        .bearer_auth(&store.api_token)
        .json(&serde_json::json!({ "name": domain }))
        .send()
        .await
        .map_err(|e| format!("No se pudo hablar con Cloudflare: {e}"))?;

    let (status, message) = if response.status().is_success() {
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        let state = body
            .get("result")
            .and_then(|value| value.get("status"))
            .and_then(|value| value.as_str())
            .unwrap_or("pending")
            .to_string();
        let message = if state == "active" {
            "Dominio activo: Cloudflare ya sirve el sitio en él.".to_string()
        } else {
            format!(
                "Dominio añadido ({state}). Si el dominio está en Cloudflare, apunta un CNAME a {}.pages.dev; si no, crea ese CNAME en tu proveedor DNS.",
                store.project
            )
        };
        (state, message)
    } else {
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        let code = body
            .get("errors")
            .and_then(|value| value.as_array())
            .and_then(|errors| errors.first())
            .and_then(|error| error.get("code"))
            .and_then(|value| value.as_i64())
            .unwrap_or(0);
        // 8000011: already on this project; 8000018: already on another one.
        if code == 8_000_011 || code == 8_000_018 {
            let message = if code == 8_000_018 {
                format!(
                    "Cloudflare dice que {domain} ya está asociado a otro proyecto de Pages. Bórralo en ese proyecto (o usa otro subdominio) para poder usarlo aquí."
                )
            } else {
                format!(
                    "El dominio ya estaba añadido. El CNAME debe apuntar a {}.pages.dev.",
                    store.project
                )
            };
            ("pending".to_string(), message)
        } else {
            let text = body
                .get("errors")
                .and_then(|value| value.as_array())
                .and_then(|errors| errors.first())
                .and_then(|error| error.get("message"))
                .and_then(|value| value.as_str())
                .unwrap_or("Cloudflare rechazó el dominio")
                .to_string();
            return Err(text);
        }
    };

    let mut message = message;
    if !zone_id.trim().is_empty() {
        match upsert_cname(&client, store, zone_id.trim(), &domain).await {
            Ok(()) => {
                message = "Dominio conectado y CNAME creado. Cloudflare puede tardar unos minutos en activarlo.".to_string();
            }
            Err(err) => {
                message = format!(
                    "Dominio añadido a Pages, pero no pude crear el CNAME ({err}). Créalo a mano: {domain} debe apuntar a {}.pages.dev.",
                    store.project
                );
            }
        }
    }
    // «Añadido» no es «funcionando»: solo vale el dominio que figura en el
    // proyecto y ya está activo. Un dominio pendiente deja el sitio en
    // `pages.dev`, que siempre responde, en vez de abrir una dirección muerta.
    let attached = attached_domains(&client, store).await.ok();
    let state = attached
        .as_ref()
        .and_then(|list| {
            list.iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(&domain))
                .map(|(_, state)| state.clone())
        })
        .unwrap_or_default();
    if state.is_empty() {
        message = format!(
            "{domain} no queda en el proyecto: {message} Mientras tanto el sitio sigue en https://{}.pages.dev.",
            store.project
        );
    } else if state != "active" {
        message = format!(
            "Dominio añadido ({state}). Mientras Cloudflare no lo active, el sitio responde en https://{}.pages.dev.",
            store.project
        );
    }
    store.domain = domain;
    store.domain_ok = state == "active";
    save(root, store)?;
    Ok(DomainReport {
        status: if state.is_empty() { status } else { state },
        message,
        site_url: site_url(store),
    })
}

/// Re-reads the custom domain from Cloudflare, so a domain that is approved
/// later becomes the site address without publishing again.
pub async fn check_domain(root: &Path, store: &mut Store) -> Result<DomainReport, String> {
    let domain = store.domain.trim().to_string();
    if domain.is_empty() {
        return Err("Conecta un dominio personalizado primero".into());
    }
    if store.api_token.trim().is_empty() {
        return Err("Falta el API Token de Cloudflare en Ajustes".into());
    }
    let client = client()?;
    ensure_project(&client, store).await?;
    let list = attached_domains(&client, store).await?;
    let state = list
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&domain))
        .map(|(_, state)| state.clone())
        .unwrap_or_default();
    let message = if state.is_empty() {
        format!(
            "{domain} no figura en este proyecto: puede estar asociado a otro proyecto de Pages (bórralo allí) o faltar añadirlo. El sitio sigue en https://{}.pages.dev.",
            store.project
        )
    } else if state == "active" {
        format!("Dominio activo: el sitio ya usa https://{domain}.")
    } else {
        format!(
            "Cloudflare aún no activa {domain} ({state}). El CNAME debe apuntar a {}.pages.dev; el certificado puede tardar unos minutos.",
            store.project
        )
    };
    store.domain_ok = state == "active";
    store.last_url = site_url(store);
    save(root, store)?;
    Ok(DomainReport {
        status: state,
        message,
        site_url: site_url(store),
    })
}

/// Opens Cloudflare inside the app, already on the token page with the needed
/// permissions marked. The window keeps its own session, so the login survives
/// restarts; nothing is read from the browser the user already has open.
pub fn open_cloudflare(app: &tauri::AppHandle) -> Result<(), String> {
    let target: tauri::Url = TOKEN_PAGE
        .parse()
        .map_err(|e| format!("Dirección de Cloudflare no válida: {e}"))?;
    if let Some(window) = app.get_webview_window("cloudflare") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.navigate(target);
        return Ok(());
    }
    let handle = app.clone();
    WebviewWindowBuilder::new(app, "cloudflare", WebviewUrl::External(target))
        .title("Cloudflare · Sticker Nesting Studio")
        .inner_size(1120.0, 860.0)
        .min_inner_size(720.0, 560.0)
        .center()
        .initialization_script(CLOUDFLARE_INIT_JS)
        .on_page_load(|webview, payload| {
            // Only the address, never the query: the login redirect carries a
            // session token there.
            log::info!(
                "ventana Cloudflare: {} {}{}",
                match payload.event() {
                    tauri::webview::PageLoadEvent::Started => "cargando",
                    tauri::webview::PageLoadEvent::Finished => "lista",
                },
                payload.url().origin().ascii_serialization(),
                payload.url().path()
            );
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                let _ = webview.show();
                let _ = webview.set_focus();
            }
        })
        .on_navigation(move |url| {
            if url.host_str() != Some("sns-capture.invalid") {
                return true;
            }
            let path = url.path().trim_start_matches('/');
            if let Some((kind, value)) = path.split_once('/') {
                if !value.is_empty() {
                    match kind {
                        "token" => {
                            log::info!("ventana Cloudflare: token detectado ({} caracteres)", value.len());
                            let _ = handle.emit("cloudflare-token", value.to_string());
                        }
                        "account" => {
                            log::info!("ventana Cloudflare: cuenta detectada");
                            let _ = handle.emit("cloudflare-account", value.to_string());
                        }
                        _ => {}
                    }
                }
            }
            // The address is a message, not a page: never leave the machine.
            false
        })
        .build()
        .map_err(|e| format!("No se pudo abrir la ventana de Cloudflare: {e}"))?;
    Ok(())
}

/// A project name for a first publish that the user does not have to invent.
fn default_project(title: &str) -> String {
    let base = slugify(title);
    if base.is_empty() {
        return "mis-stickers".to_string();
    }
    let candidate = if base.ends_with("stickers") {
        base
    } else {
        format!("{base}-stickers")
    };
    candidate.chars().take(58).collect::<String>().trim_end_matches('-').to_string()
}

/// Stores a token captured from the in-app window and fills what it can from
/// it: the Account ID (`GET /accounts`) and a default project name.
pub async fn connect(
    root: &Path,
    token: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<Status, String> {
    let token = token.trim();
    if token.len() < 20 {
        return Err("Ese token no parece válido: vuelve a crearlo en la ventana de Cloudflare".into());
    }
    let client = client()?;
    let response = client
        .get(format!("{API}/accounts"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("No se pudo comprobar el token: {e}"))?;
    if !response.status().is_success() {
        return Err(api_error(response).await);
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    let account = body
        .get("result")
        .and_then(|value| value.as_array())
        .and_then(|list| list.first())
        .and_then(|first| first.get("id"))
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();

    let mut store = load(root);
    store.api_token = token.to_string();
    if !account.is_empty() {
        store.account_id = account;
    }
    if store.project.trim().is_empty() {
        store.project = default_project(&store.title);
    }
    save(root, &store)?;
    // Nothing else to do in Cloudflare: close its window so the user stays in
    // the app, on the step that asks for the site address.
    if let Some(app) = app {
        if let Some(window) = app.get_webview_window("cloudflare") {
            let _ = window.close();
        }
    }
    Ok(status(root))
}

// --- the site's own files ---------------------------------------------------

const FAVICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#b3401c"/><circle cx="32" cy="30" r="13" fill="#f7f4ee"/><path d="M22 46h20" stroke="#f7f4ee" stroke-width="4" stroke-linecap="round"/></svg>"##;

const SITE_CSS: &str = r##"
:root {
  --paper: #f7f4ee;
  --card: #fffdf9;
  --ink: #1b1916;
  --muted: #6f675b;
  --line: #e4ddd0;
  --accent: #b3401c;
  --accent-soft: #f6e4db;
  --radius: 14px;
}
* { box-sizing: border-box; }
html { scroll-behavior: smooth; }
body {
  margin: 0;
  background: var(--paper);
  color: var(--ink);
  font: 16px/1.6 ui-sans-serif, system-ui, "Segoe UI", Roboto, sans-serif;
  -webkit-font-smoothing: antialiased;
}
a { color: inherit; }
img { max-width: 100%; display: block; }
.wrap { width: min(1120px, 100%); margin: 0 auto; padding: 0 24px; }
.top { position: sticky; top: 0; z-index: 20; border-bottom: 1px solid var(--line); background: rgba(247,244,238,.92); backdrop-filter: blur(8px); }
.top-inner { display: flex; align-items: center; justify-content: space-between; height: 64px; gap: 16px; }
.brand { font-family: "Iowan Old Style", "Palatino Linotype", Georgia, serif; font-size: 20px; font-weight: 600; text-decoration: none; letter-spacing: .01em; }
.nav { display: flex; gap: 18px; font-size: 14px; }
.nav a { text-decoration: none; color: var(--muted); }
.nav a:hover { color: var(--ink); }
main { padding: 40px 24px 80px; }
h1, h2, h3 { font-family: "Iowan Old Style", "Palatino Linotype", Georgia, serif; font-weight: 600; line-height: 1.15; margin: 0; letter-spacing: .005em; }
h1 { font-size: clamp(32px, 5vw, 48px); }
h2 { font-size: 24px; }
h3 { font-size: 16px; }
.kicker { margin: 0 0 10px; font-size: 12px; letter-spacing: .16em; text-transform: uppercase; color: var(--accent); font-weight: 600; }
.lead { max-width: 54ch; color: var(--muted); font-size: 17px; margin: 14px 0 0; }
.hero { padding: 48px 0 56px; border-bottom: 1px solid var(--line); margin-bottom: 40px; }
.hero-actions { display: flex; gap: 10px; flex-wrap: wrap; margin-top: 24px; }
.btn {
  display: inline-flex; align-items: center; justify-content: center; gap: 6px;
  height: 40px; padding: 0 18px; border-radius: 999px; border: 1px solid var(--line);
  background: var(--card); color: var(--ink); font-size: 14px; font-weight: 500;
  text-decoration: none; cursor: pointer; transition: border-color .15s, background .15s, transform .15s;
}
.btn:hover { border-color: #cfc4b2; transform: translateY(-1px); }
.btn.primary { background: var(--accent); border-color: var(--accent); color: #fff; }
.btn.primary:hover { background: #9c3617; }
.btn.add { height: 32px; padding: 0 14px; font-size: 13px; }
.btn.wide { width: 100%; margin: 12px 0 6px; }
.link { color: var(--accent); text-decoration: none; font-size: 14px; }
.section-head { display: flex; align-items: baseline; justify-content: space-between; gap: 16px; margin: 36px 0 18px; }
.muted { color: var(--muted); }
.small { font-size: 13px; }
.chips { display: flex; flex-wrap: wrap; gap: 8px; }
.chip { display: inline-flex; align-items: center; gap: 8px; padding: 7px 14px; border: 1px solid var(--line); border-radius: 999px; background: var(--card); text-decoration: none; font-size: 14px; }
.chip span { color: var(--muted); font-size: 12px; }
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(180px, 1fr)); gap: 18px; }
.card { display: flex; flex-direction: column; background: var(--card); border: 1px solid var(--line); border-radius: var(--radius); overflow: hidden; transition: border-color .15s, transform .15s; }
.card:hover { border-color: #cfc4b2; transform: translateY(-2px); }
.card-media { display: block; padding: 16px; background: #fbf8f2; }
.card-media img { width: 100%; aspect-ratio: 1; object-fit: contain; }
.no-img { display: grid; place-items: center; aspect-ratio: 1; color: var(--muted); font-size: 12px; border: 1px dashed var(--line); border-radius: 10px; }
.no-img.large { min-height: 280px; }
.card-body { padding: 12px 14px 14px; display: flex; flex-direction: column; gap: 6px; flex: 1; }
.card-body h3 { margin: 0; }
.card-body h3 a { text-decoration: none; }
.meta { margin: 0; font-size: 13px; color: var(--muted); }
.meta a, .meta-link { color: var(--accent); text-decoration: none; }
.card-foot { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-top: auto; padding-top: 8px; }
.crumbs { font-size: 13px; color: var(--muted); margin-bottom: 26px; }
.crumbs a { text-decoration: none; }
.detail { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); gap: 48px; align-items: start; }
.detail-media { background: var(--card); border: 1px solid var(--line); border-radius: var(--radius); padding: 32px; }
.detail-img { width: 100%; max-height: 460px; object-fit: contain; margin: 0 auto; }
.detail-info h1 { margin-bottom: 10px; }
.facts { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 14px; margin: 26px 0; padding: 18px 0; border-top: 1px solid var(--line); border-bottom: 1px solid var(--line); }
.facts dt { font-size: 11px; letter-spacing: .1em; text-transform: uppercase; color: var(--muted); }
.facts dd { margin: 4px 0 0; font-size: 14px; }
.tags { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 24px; }
.tag { font-size: 12px; padding: 4px 10px; border-radius: 999px; background: var(--accent-soft); color: #7a2c12; }
.buy { display: flex; align-items: end; gap: 10px; flex-wrap: wrap; margin-bottom: 10px; }
.buy label { font-size: 12px; color: var(--muted); display: block; margin-bottom: 4px; }
.buy input { width: 78px; height: 40px; padding: 0 10px; border: 1px solid var(--line); border-radius: 10px; background: var(--card); color: var(--ink); font-size: 14px; }
.searchbar { margin: 18px 0 8px; }
.searchbar input { width: 100%; height: 52px; padding: 0 18px; font-size: 16px; border: 1px solid var(--line); border-radius: 999px; background: var(--card); color: var(--ink); }
.searchbar input:focus { outline: 2px solid var(--accent-soft); border-color: var(--accent); }
.empty, .notice { padding: 24px; border: 1px dashed var(--line); border-radius: var(--radius); color: var(--muted); }
.groups { display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 14px; }
.group-card { display: flex; flex-direction: column; gap: 4px; padding: 20px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); text-decoration: none; }
.group-card:hover { border-color: var(--accent); }
.group-name { font-family: "Iowan Old Style", Georgia, serif; font-size: 19px; }
.group-count { color: var(--muted); font-size: 13px; }
.group-go { margin-top: 10px; color: var(--accent); font-size: 13px; }
.block { margin-top: 48px; }
.saved-groups { display: grid; gap: 10px; }
.saved-group { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 12px 16px; border: 1px solid var(--line); border-radius: 12px; background: var(--card); font-size: 14px; }
.saved-group a { color: var(--accent); text-decoration: none; }
.order { display: grid; gap: 12px; }
.order-row { display: grid; grid-template-columns: 72px minmax(0, 1fr) auto; gap: 16px; align-items: center; padding: 12px; border: 1px solid var(--line); border-radius: 12px; background: var(--card); }
.order-row img { width: 72px; height: 72px; object-fit: contain; background: #fbf8f2; border-radius: 8px; }
.order-name { font-weight: 500; }
.order-qty { font-variant-numeric: tabular-nums; color: var(--muted); font-size: 14px; }
.order-total { display: flex; justify-content: space-between; padding: 16px 4px; font-size: 14px; color: var(--muted); }
.order-actions { display: flex; gap: 10px; flex-wrap: wrap; }
.order-link { width: 100%; padding: 12px; border: 1px solid var(--line); border-radius: 10px; background: var(--card); color: var(--ink); font-size: 13px; }
.cart-fab { position: fixed; right: 20px; bottom: 20px; z-index: 30; display: inline-flex; align-items: center; gap: 8px; height: 46px; padding: 0 18px; border: 0; border-radius: 999px; background: var(--ink); color: #fff; font-size: 14px; font-weight: 500; cursor: pointer; box-shadow: 0 8px 24px rgba(27,25,22,.18); }
.cart-fab span { display: inline-grid; place-items: center; min-width: 22px; height: 22px; padding: 0 6px; border-radius: 999px; background: var(--accent); font-size: 12px; }
.cart-panel { position: fixed; right: 20px; bottom: 80px; z-index: 31; width: min(360px, calc(100vw - 40px)); max-height: 70vh; overflow: auto; padding: 18px; border: 1px solid var(--line); border-radius: 16px; background: var(--card); box-shadow: 0 18px 50px rgba(27,25,22,.18); }
.cart-head { display: flex; align-items: center; justify-content: space-between; margin-bottom: 12px; }
.icon { border: 0; background: none; font-size: 16px; cursor: pointer; color: var(--muted); }
.cart-items { display: grid; gap: 10px; margin-bottom: 8px; }
.cart-row { display: grid; grid-template-columns: minmax(0, 1fr) auto auto; gap: 8px; align-items: center; font-size: 14px; }
.qty { display: inline-flex; align-items: center; gap: 6px; }
.qty button { width: 26px; height: 26px; border: 1px solid var(--line); border-radius: 8px; background: var(--paper); cursor: pointer; }
.qty span { min-width: 18px; text-align: center; font-variant-numeric: tabular-nums; }
.foot { border-top: 1px solid var(--line); padding: 28px 0 40px; color: var(--muted); font-size: 13px; }
.foot p { margin: 0 0 4px; }
@media (max-width: 760px) {
  .detail { grid-template-columns: 1fr; gap: 24px; }
  .facts { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  main { padding: 24px 20px 80px; }
  .top-inner { height: 58px; }
}
"##;

const SITE_JS: &str = r##"
(function () {
  var CART_KEY = "sns.cart.v1";
  var GROUPS_KEY = "sns.groups.v1";
  var cart = {};
  var catalog = null;

  function read(key, fallback) {
    try { var raw = localStorage.getItem(key); return raw ? JSON.parse(raw) : fallback; }
    catch (err) { return fallback; }
  }
  function write(key, value) {
    try { localStorage.setItem(key, JSON.stringify(value)); } catch (err) {}
  }
  function encode(value) {
    var bytes = new TextEncoder().encode(JSON.stringify(value));
    var bin = "";
    bytes.forEach(function (byte) { bin += String.fromCharCode(byte); });
    return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }
  function decode(value) {
    var base = value.replace(/-/g, "+").replace(/_/g, "/");
    var bin = atob(base);
    var bytes = Uint8Array.from(bin, function (ch) { return ch.charCodeAt(0); });
    return JSON.parse(new TextDecoder().decode(bytes));
  }
  function loadCatalog() {
    if (catalog) return Promise.resolve(catalog);
    return fetch("/data/catalog.json").then(function (res) { return res.json(); })
      .then(function (data) { catalog = data; return data; });
  }
  function count() {
    return Object.keys(cart).reduce(function (sum, id) { return sum + (cart[id] || 0); }, 0);
  }
  function save() { write(CART_KEY, cart); paint(); }
  function add(id, qty) {
    if (!id) return;
    cart[id] = Math.min(200, (cart[id] || 0) + (qty || 1));
    save();
  }
  function setQty(id, qty) {
    if (qty <= 0) delete cart[id]; else cart[id] = Math.min(200, qty);
    save();
  }
  function groupLink() {
    var entries = Object.keys(cart).filter(function (id) { return cart[id] > 0; });
    var readable = entries.map(function (id) {
      var found = catalog && catalog.stickers.find(function (item) { return item.id === id; });
      return (found ? found.slug : id.slice(0, 6)) + "-x" + cart[id];
    }).join("_");
    var payload = encode({ v: 1, i: entries.map(function (id) { return [id, cart[id]]; }) });
    return location.origin + "/grupo/?d=" + payload + "&g=" + encodeURIComponent(readable || "grupo");
  }

  function paint() {
    var badge = document.getElementById("cart-count");
    if (badge) badge.textContent = String(count());
    var panel = document.getElementById("cart-panel");
    var list = document.getElementById("cart-items");
    var link = document.getElementById("cart-group");
    if (!list) return;
    var entries = Object.keys(cart).filter(function (id) { return cart[id] > 0; });
    list.innerHTML = "";
    if (!entries.length) {
      list.innerHTML = '<p class="muted small">El carrito está vacío. Añade stickers para armar un grupo.</p>';
    }
    entries.forEach(function (id) {
      var found = catalog && catalog.stickers.find(function (item) { return item.id === id; });
      var row = document.createElement("div");
      row.className = "cart-row";
      var name = document.createElement("span");
      name.textContent = found ? found.name : id.slice(0, 8);
      var qty = document.createElement("span");
      qty.className = "qty";
      var minus = document.createElement("button");
      minus.type = "button"; minus.textContent = "−"; minus.setAttribute("aria-label", "Quitar uno");
      minus.addEventListener("click", function () { setQty(id, cart[id] - 1); });
      var value = document.createElement("span");
      value.textContent = String(cart[id]);
      var plus = document.createElement("button");
      plus.type = "button"; plus.textContent = "+"; plus.setAttribute("aria-label", "Añadir uno");
      plus.addEventListener("click", function () { setQty(id, cart[id] + 1); });
      qty.appendChild(minus); qty.appendChild(value); qty.appendChild(plus);
      var remove = document.createElement("button");
      remove.type = "button"; remove.className = "icon"; remove.textContent = "✕";
      remove.setAttribute("aria-label", "Quitar del carrito");
      remove.addEventListener("click", function () { setQty(id, 0); });
      row.appendChild(name); row.appendChild(qty); row.appendChild(remove);
      list.appendChild(row);
    });
    if (link) {
      link.href = entries.length ? groupLink() : "/stickers/";
      link.textContent = entries.length ? "Crear enlace del grupo" : "Elegir stickers";
    }
    if (panel) panel.hidden = panel.hidden;
  }

  document.addEventListener("click", function (event) {
    var addBtn = event.target.closest("[data-add]");
    if (addBtn) {
      var input = addBtn.getAttribute("data-add-qty");
      var qty = 1;
      if (input) {
        var field = document.getElementById(input);
        qty = field ? Math.max(1, Math.min(200, parseInt(field.value, 10) || 1)) : 1;
      }
      add(addBtn.getAttribute("data-add"), qty);
      addBtn.textContent = "Añadido ✓";
      window.setTimeout(function () { addBtn.textContent = addBtn.getAttribute("data-add-qty") ? "Añadir al carrito" : "Añadir"; }, 1200);
      return;
    }
    if (event.target.closest("#cart-fab")) {
      var panel = document.getElementById("cart-panel");
      if (panel) panel.hidden = !panel.hidden;
      return;
    }
    if (event.target.closest("[data-cart-close]")) {
      var open = document.getElementById("cart-panel");
      if (open) open.hidden = true;
    }
  });

  // Search page: filters the cards already on the page, so no request is made.
  function setupSearch() {
    var field = document.getElementById("search");
    var grid = document.getElementById("catalog");
    if (!field || !grid) return;
    var params = new URLSearchParams(location.search);
    if (params.get("q")) field.value = params.get("q");
    var empty = document.getElementById("search-empty");
    var label = document.getElementById("search-count");
    var cards = Array.prototype.slice.call(grid.querySelectorAll("[data-search]"));
    function apply() {
      var term = field.value.trim().toLowerCase();
      var shown = 0;
      cards.forEach(function (card) {
        var hit = !term || card.getAttribute("data-search").toLowerCase().indexOf(term) >= 0;
        card.hidden = !hit;
        if (hit) shown += 1;
      });
      if (empty) empty.hidden = shown > 0;
      if (label) label.textContent = term ? shown + " de " + cards.length + " stickers" : "";
    }
    field.addEventListener("input", apply);
    apply();
  }

  // The order page: reads the group from its own link.
  function setupOrder() {
    var root = document.getElementById("order");
    if (!root) return;
    var params = new URLSearchParams(location.search);
    var raw = params.get("d");
    if (!raw) {
      root.innerHTML = '<p class="notice">Este enlace no lleva ningún grupo. <a href="/stickers/">Elegir stickers</a></p>';
      return;
    }
    var data;
    try { data = decode(raw); } catch (err) { data = null; }
    if (!data || !Array.isArray(data.i) || !data.i.length) {
      root.innerHTML = '<p class="notice">El enlace del grupo está incompleto o dañado.</p>';
      return;
    }
    loadCatalog().then(function (cat) {
      var rows = "";
      var units = 0;
      data.i.forEach(function (pair) {
        var id = pair[0], qty = Math.max(1, Math.min(200, Number(pair[1]) || 1));
        var found = cat.stickers.find(function (item) { return item.id === id; });
        units += qty;
        rows += '<div class="order-row">' +
          (found && found.img ? '<img src="' + found.img + '" alt="" loading="lazy">' : '<div class="no-img"></div>') +
          '<div><div class="order-name">' + (found ? escapeHtml(found.name) : "Sticker retirado") + '</div>' +
          (found ? '<div class="muted small">' + escapeHtml(found.serie || "") + '</div>' : "") +
          '</div><div class="order-qty">' + qty + ' u.</div></div>';
      });
      root.innerHTML =
        '<p class="lead">' + data.i.length + ' stickers · ' + units + ' unidades</p>' +
        rows +
        '<div class="order-total"><span>Total</span><span>' + units + ' unidades</span></div>' +
        '<div class="order-actions">' +
        '<button class="btn primary" type="button" id="copy-link">Copiar enlace</button>' +
        '<button class="btn" type="button" id="save-group">Guardar en mis grupos</button>' +
        '<button class="btn" type="button" id="to-cart">Añadir al carrito</button>' +
        '</div>' +
        '<label class="muted small" for="order-link">Enlace del grupo (pégalo en la app para generar la hoja)</label>' +
        '<input class="order-link" id="order-link" readonly value="' + escapeHtml(location.href) + '">';

      var copy = document.getElementById("copy-link");
      copy.addEventListener("click", function () {
        var text = location.href;
        if (navigator.clipboard) navigator.clipboard.writeText(text).then(function () { copy.textContent = "Copiado ✓"; });
        else { var field = document.getElementById("order-link"); field.select(); document.execCommand("copy"); copy.textContent = "Copiado ✓"; }
      });
      document.getElementById("save-group").addEventListener("click", function () {
        var groups = read(GROUPS_KEY, []);
        groups = groups.filter(function (item) { return item.d !== raw; });
        groups.unshift({ d: raw, g: params.get("g") || "Grupo", at: Date.now(), units: units, items: data.i.length });
        write(GROUPS_KEY, groups.slice(0, 40));
        document.getElementById("save-group").textContent = "Guardado ✓";
      });
      document.getElementById("to-cart").addEventListener("click", function () {
        data.i.forEach(function (pair) { cart[pair[0]] = Math.max(cart[pair[0]] || 0, Math.min(200, Number(pair[1]) || 1)); });
        save();
        document.getElementById("to-cart").textContent = "Añadido ✓";
      });
    });
  }

  function setupSavedGroups() {
    var root = document.getElementById("saved-groups");
    if (!root) return;
    var groups = read(GROUPS_KEY, []);
    var empty = document.getElementById("saved-groups-empty");
    if (empty) empty.hidden = groups.length > 0;
    groups.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "saved-group";
      var label = document.createElement("span");
      label.textContent = item.items + " stickers · " + item.units + " unidades";
      var link = document.createElement("a");
      link.href = "/grupo/?d=" + item.d + "&g=" + encodeURIComponent(item.g || "grupo");
      link.textContent = "Abrir grupo";
      row.appendChild(label); row.appendChild(link);
      root.appendChild(row);
    });
  }

  function escapeHtml(text) {
    return String(text).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }

  cart = read(CART_KEY, {});
  loadCatalog().then(function () { paint(); });
  paint();
  setupSearch();
  setupOrder();
  setupSavedGroups();
})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_an_address_piece() {
        assert_eq!(slugify("Pokémon Pikachu"), "pokemon-pikachu");
        assert_eq!(slugify("  ¡Hola, mundo!  "), "hola-mundo");
        assert_eq!(slugify("Ñandú / 42"), "nandu-42");
        assert_eq!(slugify(""), "");
    }

    #[test]
    fn a_group_link_carries_its_order() {
        let payload = URL_SAFE_NO_PAD.encode(br#"{"v":1,"i":[["a",3],["b",1],["a",2],["c",0]]}"#);
        let url = format!("https://stickers.test/grupo/?d={payload}&g=algo-x3");
        let items = decode_order(&url).unwrap();
        assert_eq!(items, vec![("a".into(), 5), ("b".into(), 1), ("c".into(), 1)]);

        // A bare payload is accepted too.
        assert_eq!(decode_order(&payload).unwrap().len(), 3);
        assert!(decode_order("https://stickers.test/stickers/").is_err());
        assert!(decode_order("").is_err());
    }

    #[test]
    fn the_site_lists_one_page_per_sticker() {
        let root = std::env::temp_dir().join(format!("sns-publish-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("files")).unwrap();
        let sticker = db::Sticker {
            id: "11111111-2222-3333-4444-555555555555".into(),
            name: "Pikachu".into(),
            ext: "png".into(),
            kind: "raster".into(),
            width_px: 300.0,
            height_px: 300.0,
            width_mm: 50.0,
            height_mm: 50.0,
            dpi: 300.0,
            has_alpha: true,
            size_bytes: 10,
            created_at: 1,
            file_name: "missing.png".into(),
            file_path: String::new(),
            thumb_path: String::new(),
            tags: vec!["amarillo".into()],
            serie: "Pokémon".into(),
            tipo: "anime".into(),
            ai_at: 0,
            classified_at: 0,
            texto: String::new(),
        };
        let store = Store {
            project: "mi-tienda".into(),
            ..Store::default()
        };
        let report = build(&root, &store, &[sticker]).unwrap();
        assert_eq!(report.stickers, 1);
        assert!(report.pages >= 6, "páginas: {}", report.pages);
        let site = root.join("site");
        assert!(site.join("index.html").is_file());
        assert!(site.join("stickers/pikachu-111111/index.html").is_file());
        assert!(site.join("series/pokemon/index.html").is_file());
        assert!(site.join("grupo/index.html").is_file());
        assert!(site.join("sitemap.xml").is_file());
        assert!(site.join("data/catalog.json").is_file());
        let html = fs::read_to_string(site.join("stickers/pikachu-111111/index.html")).unwrap();
        assert!(html.contains("https://mi-tienda.pages.dev/stickers/pikachu-111111/"));
        let _ = fs::remove_dir_all(&root);
    }
}

// ---------------------------------------------------------------------------
// Local preview server: serves the built site on 127.0.0.1 so the user can
// check how it looks before publishing.
// ---------------------------------------------------------------------------
static PREVIEW_PORT: AtomicU16 = AtomicU16::new(0);
static PREVIEW_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static PREVIEW_STARTED: AtomicBool = AtomicBool::new(false);

fn preview_content_type(name: &str) -> &'static str {
    content_type(name)
}

fn serve_one(mut stream: TcpStream) {
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("/");

    let dir = PREVIEW_DIR.lock().ok().and_then(|g| g.clone());
    let Some(dir) = dir else {
        let _ = stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n");
        return;
    };

    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    // Strip query string.
    let rel = rel.split('?').next().unwrap_or(rel);
    let target = dir.join(rel);

    let canon_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
    let canon_target = target.canonicalize().unwrap_or_else(|_| target.clone());
    if !canon_target.starts_with(&canon_dir) {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    let file_path = if canon_target.is_dir() {
        canon_target.join("index.html")
    } else {
        canon_target
    };

    match fs::read(&file_path) {
        Ok(bytes) => {
            let ct = preview_content_type(file_path.to_str().unwrap_or(""));
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                ct,
                bytes.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&bytes);
        }
        Err(_) => {
            // SPA-ish fallback: index.html
            if let Ok(bytes) = fs::read(dir.join("index.html")) {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&bytes);
            } else {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            }
        }
    }
}

pub fn preview(root: &Path, store: &Store, stickers: &[db::Sticker]) -> Result<String, String> {
    let built = build(root, store, stickers)?;
    let dir = PathBuf::from(&built.dir);
    *PREVIEW_DIR.lock().map_err(|e| e.to_string())? = Some(dir);

    if !PREVIEW_STARTED.swap(true, Ordering::SeqCst) {
        std::thread::spawn(|| {
            let mut port = 8799u16;
            let listener = loop {
                match TcpListener::bind(("127.0.0.1", port)) {
                    Ok(l) => break l,
                    Err(_) => {
                        port += 1;
                        if port > 8820 {
                            return;
                        }
                    }
                }
            };
            PREVIEW_PORT.store(port, Ordering::SeqCst);
            for stream in listener.incoming() {
                if let Ok(s) = stream {
                    let _ = std::thread::spawn(move || serve_one(s));
                }
            }
        });
        for _ in 0..100 {
            if PREVIEW_PORT.load(Ordering::SeqCst) != 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    let port = PREVIEW_PORT.load(Ordering::SeqCst);
    if port == 0 {
        return Err("No se pudo iniciar el servidor de vista previa".into());
    }
    Ok(format!("http://127.0.0.1:{}/", port))
}
