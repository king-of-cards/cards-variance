// Finding related cards. These routes are public (no login), for customers.
//
//   GET  /related?sku=KC-1042&limit=8   related cards for a SKU
//   POST /related/image                 form field "image": a photo or screenshot of a card
//   POST /related/link                  JSON { "url": "https://..." }: a link to a card image
//   GET  /skus?q=KC-10                  SKU suggestions while typing
//
// Every search answers with four groups, each with SKUs:
//   colour  - cards with the same colours
//   size    - cards with the same size (real height x width in cm when the
//             SKU list has them, otherwise the shape in the photo), then GSM
//   design  - cards with a similar layout and pattern (any colour)
//   image   - cards that look most alike overall
//
// For a photo or link, we first check whether it is one of the catalogue's
// own cards. If it is, that SKU is returned as "matched", and its saved
// size/colour/design labels are used too.

use axum::{
    extract::{Multipart, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};

use crate::catalog::{fingerprint, CardMeta, CatalogCard};
use crate::error::ApiError;
use crate::features::{self, Features};
use crate::fetch;
use crate::AppState;

const DEFAULT_LIMIT: usize = 8;
const MAX_LIMIT: usize = 24;

// How alike (overall) a photo must be to a catalogue card to count as that card
const SAME_CARD_SCORE: f32 = 0.86;

// Biggest photo a customer can upload: 10 MB
const MAX_CUSTOMER_IMAGE: usize = 10 * 1024 * 1024;

// ---------- What we send back ----------

#[derive(Serialize)]
pub struct CardHit {
    sku: String,
    name: Option<String>,
    image_url: String,
    score: u8, // 0..100
    palette: Vec<String>,
    size_label: Option<String>,
    color_label: Option<String>,
    design_label: Option<String>,
    dimensions: Option<String>, // "29 x 23 cm"
    gsm: Option<String>,
    weight_g: Option<f64>,
}

#[derive(Serialize)]
pub struct Group {
    key: &'static str,
    title: &'static str,
    description: &'static str,
    items: Vec<CardHit>,
}

#[derive(Serialize)]
pub struct QueryInfo {
    kind: &'static str, // "sku", "image" or "link"
    sku: Option<String>,
    name: Option<String>,
    image_url: Option<String>,
    palette: Vec<String>,
    size_label: Option<String>,
    shape: String, // "Portrait 5 : 7" etc.
    dimensions: Option<String>,
    gsm: Option<String>,
    weight_g: Option<f64>,
}

#[derive(Serialize)]
pub struct RelatedResponse {
    query: QueryInfo,
    matched: Option<CardHit>, // photo/link searches: the catalogue card it shows
    groups: Vec<Group>,
}

// ---------- Scoring ----------

struct Target<'a> {
    features: &'a Features,
    meta: Option<&'a CardMeta>, // labels, when the target is a catalogue card
}

fn same_label(a: Option<&String>, b: &Option<String>) -> Option<bool> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.trim().eq_ignore_ascii_case(b.trim())),
        _ => None,
    }
}

// Mixes the picture-based score with your own labels, when both cards have one
fn with_label(visual: f32, label: Option<bool>) -> f32 {
    match label {
        Some(true) => 0.7 * visual + 0.3,
        Some(false) => 0.7 * visual,
        None => visual,
    }
}

fn hit(card: &CatalogCard, score: f32) -> CardHit {
    CardHit {
        sku: card.meta.sku.clone(),
        name: card.meta.name.clone(),
        image_url: card.meta.image_url.clone(),
        score: (score.clamp(0.0, 1.0) * 100.0).round() as u8,
        palette: card.features.palette.clone(),
        size_label: card.meta.size_label.clone(),
        color_label: card.meta.color_label.clone(),
        design_label: card.meta.design_label.clone(),
        dimensions: dimensions(&card.meta),
        gsm: card.meta.gsm.clone(),
        weight_g: card.meta.weight_g,
    }
}

// "29 x 23 cm" (height x width), without needless ".0"
fn dimensions(meta: &CardMeta) -> Option<String> {
    let (h, w) = (meta.height_cm?, meta.width_cm?);
    let fmt = |v: f64| {
        let r = (v * 10.0).round() / 10.0;
        if r.fract() == 0.0 { format!("{}", r as i64) } else { format!("{r}") }
    };
    Some(format!("{} x {} cm", fmt(h), fmt(w)))
}

// How close two cards' real sizes are. 1.0 = same size; about 0.88 when
// 0.7 cm apart in total; about 0.37 when 2 cm apart; near 0 beyond 4 cm.
// A portrait and a landscape card of the same size still score highly.
fn measured_size_similarity(a: &CardMeta, b: &CardMeta) -> Option<f32> {
    let (ah, aw, bh, bw) = (a.height_cm?, a.width_cm?, b.height_cm?, b.width_cm?);
    let (a_long, a_short) = (ah.max(aw), ah.min(aw));
    let (b_long, b_short) = (bh.max(bw), bh.min(bw));
    let distance = ((a_long - b_long).powi(2) + (a_short - b_short).powi(2)).sqrt();
    let mut score = (-(distance / 2.0).powi(2)).exp();
    let a_portrait = ah >= aw;
    let b_portrait = bh >= bw;
    if a_portrait != b_portrait && (a_long - a_short) > 0.5 {
        score *= 0.9; // same size, turned the other way
    }
    Some(score as f32)
}

// How close two cards' paper weights are. "300,270" (two papers) counts
// whichever pair of values is closest. 1.0 = same GSM; 0.6 at 20 GSM apart.
fn gsm_similarity(a: &CardMeta, b: &CardMeta) -> Option<f32> {
    let values = |g: &Option<String>| -> Vec<f64> {
        g.as_deref().unwrap_or("").split(',').filter_map(|v| v.trim().parse().ok()).collect()
    };
    let (av, bv) = (values(&a.gsm), values(&b.gsm));
    let closest = av
        .iter()
        .flat_map(|x| bv.iter().map(move |y| (x - y).abs()))
        .fold(f64::INFINITY, f64::min);
    if closest.is_finite() { Some((-closest / 40.0).exp() as f32) } else { None }
}

fn build_groups(cards: &[CatalogCard], target: &Target, exclude: Option<&str>, limit: usize) -> Vec<Group> {
    let t = target.features;
    let label = |pick: fn(&CardMeta) -> &Option<String>, card: &CatalogCard| {
        same_label(target.meta.and_then(|m| pick(m).as_ref()), pick(&card.meta))
    };

    // (index, colour, size, design, overall)
    let mut scored: Vec<(usize, f32, f32, f32, f32)> = cards
        .iter()
        .enumerate()
        .filter(|(_, c)| exclude.is_none_or(|sku| !c.meta.sku.eq_ignore_ascii_case(sku)))
        .map(|(i, c)| {
            let f = &c.features;
            let overall = features::image_similarity(t, f);
            let colour = with_label(features::color_similarity(t, f), label(|m| &m.color_label, c));
            let design = with_label(features::design_similarity(t, f), label(|m| &m.design_label, c));
            // Size: real measurements first, then your size labels, then the photo's shape.
            // When both cards have a GSM, it counts for a little too.
            let shape = features::shape_similarity(t, f);
            let measured = target.meta.and_then(|m| measured_size_similarity(m, &c.meta));
            let mut size = match (measured, label(|m| &m.size_label, c)) {
                (Some(m), _) => m,
                (None, Some(true)) => 0.85 + 0.15 * shape,
                (None, Some(false)) => 0.25 * shape,
                (None, None) => shape,
            };
            // (a card with no GSM recorded gets half marks, so known matches rank first)
            if target.meta.is_some_and(|m| m.gsm.is_some()) {
                let g = target.meta.and_then(|m| gsm_similarity(m, &c.meta)).unwrap_or(0.5);
                size = 0.85 * size + 0.15 * g;
            }
            // Within each group, overall look breaks ties (e.g. many cards of one size)
            (i, 0.85 * colour + 0.15 * overall, 0.85 * size + 0.15 * overall, 0.85 * design + 0.15 * overall, overall)
        })
        .collect();

    let mut top = |pick: fn(&(usize, f32, f32, f32, f32)) -> f32| -> Vec<CardHit> {
        scored.sort_by(|a, b| pick(b).partial_cmp(&pick(a)).unwrap_or(std::cmp::Ordering::Equal));
        scored.iter().take(limit).map(|s| hit(&cards[s.0], pick(s))).collect()
    };

    vec![
        Group {
            key: "color",
            title: "Same colours",
            description: "Cards that use the same colours.",
            items: top(|s| s.1),
        },
        Group {
            key: "size",
            title: "Same size",
            description: "Cards of the same size, then the same paper (GSM).",
            items: top(|s| s.2),
        },
        Group {
            key: "design",
            title: "Similar design",
            description: "Similar layout and pattern, in any colour.",
            items: top(|s| s.3),
        },
        Group {
            key: "image",
            title: "Looks alike",
            description: "Cards that look most alike overall.",
            items: top(|s| s.4),
        },
    ]
}

// "Portrait 5 : 7" from the width/height ratio
fn describe_shape(aspect: f32) -> String {
    let orientation = if aspect > 1.05 {
        "Landscape"
    } else if aspect < 0.95 {
        "Portrait"
    } else {
        return "Square".to_string();
    };
    let (long, short) = if aspect > 1.0 { (aspect, 1.0) } else { (1.0 / aspect, 1.0) };
    // find a small whole-number ratio close to it, like 5:7 or 2:3
    let mut best = (1, 1, f32::MAX);
    for s in 1..=12 {
        let l = (long / short * s as f32).round() as i32;
        let err = (l as f32 / s as f32 - long).abs();
        if err < best.2 - 0.01 {
            best = (s, l, err);
        }
    }
    if aspect > 1.0 {
        format!("{orientation} {} : {}", best.1, best.0)
    } else {
        format!("{orientation} {} : {}", best.0, best.1)
    }
}

fn limit_of(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

fn empty_catalogue() -> ApiError {
    ApiError::not_found("The card catalogue is empty. Upload the SKU list first.")
}

// ---------- Routes ----------

#[derive(Deserialize)]
pub struct SkuQuery {
    sku: Option<String>,
    limit: Option<usize>,
}

// GET /related?sku=...
pub async fn by_sku(State(state): State<AppState>, Query(q): Query<SkuQuery>) -> Result<Json<RelatedResponse>, ApiError> {
    let sku = q.sku.unwrap_or_default().trim().to_string();
    if sku.is_empty() {
        return Err(ApiError::bad_request("Enter a SKU."));
    }
    let cards = state.catalog.read().unwrap();
    if cards.is_empty() {
        return Err(empty_catalogue());
    }
    let card = cards
        .iter()
        .find(|c| c.meta.sku.eq_ignore_ascii_case(&sku))
        .ok_or_else(|| ApiError::not_found(format!("No card with SKU {sku}. Check the code and try again.")))?;

    let target = Target { features: &card.features, meta: Some(&card.meta) };
    let groups = build_groups(&cards, &target, Some(&card.meta.sku), limit_of(q.limit));

    Ok(Json(RelatedResponse {
        query: QueryInfo {
            kind: "sku",
            sku: Some(card.meta.sku.clone()),
            name: card.meta.name.clone(),
            image_url: Some(card.meta.image_url.clone()),
            palette: card.features.palette.clone(),
            size_label: card.meta.size_label.clone(),
            shape: describe_shape(card.features.aspect),
            dimensions: dimensions(&card.meta),
            gsm: card.meta.gsm.clone(),
            weight_g: card.meta.weight_g,
        },
        matched: None,
        groups,
    }))
}

// Shared by photo and link searches
fn search_by_features(state: &AppState, features: Features, kind: &'static str, link: Option<String>, limit: usize) -> Result<RelatedResponse, ApiError> {
    let cards = state.catalog.read().unwrap();
    if cards.is_empty() {
        return Err(empty_catalogue());
    }

    // Is this one of our own cards?
    let best = cards
        .iter()
        .map(|c| (c, features::same_card_score(&features, &c.features)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let matched = best.filter(|(_, score)| *score >= SAME_CARD_SCORE);

    let response = match matched {
        // Yes: search from that card, with its labels, and leave it out of the lists
        Some((card, score)) => {
            let target = Target { features: &card.features, meta: Some(&card.meta) };
            RelatedResponse {
                query: QueryInfo {
                    kind,
                    sku: Some(card.meta.sku.clone()),
                    name: card.meta.name.clone(),
                    image_url: link,
                    palette: features.palette.clone(),
                    size_label: card.meta.size_label.clone(),
                    shape: describe_shape(card.features.aspect),
                    dimensions: dimensions(&card.meta),
                    gsm: card.meta.gsm.clone(),
                    weight_g: card.meta.weight_g,
                },
                matched: Some(hit(card, score)),
                groups: build_groups(&cards, &target, Some(&card.meta.sku), limit),
            }
        }
        // No: search from the picture itself
        None => {
            let target = Target { features: &features, meta: None };
            RelatedResponse {
                query: QueryInfo {
                    kind,
                    sku: None,
                    name: None,
                    image_url: link,
                    palette: features.palette.clone(),
                    size_label: None,
                    shape: describe_shape(features.aspect),
                    dimensions: None,
                    gsm: None,
                    weight_g: None,
                },
                matched: None,
                groups: build_groups(&cards, &target, None, limit),
            }
        }
    };
    Ok(response)
}

// POST /related/image   (multipart: "image" = the file, optional "limit")
pub async fn by_image(State(state): State<AppState>, mut multipart: Multipart) -> Result<Json<RelatedResponse>, ApiError> {
    let mut image: Option<Vec<u8>> = None;
    let mut limit = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Couldn't read the upload: {e}")))?
    {
        match field.name() {
            Some("limit") => limit = field.text().await.ok().and_then(|t| t.trim().parse().ok()),
            _ if field.file_name().is_some() && image.is_none() => {
                let data = field.bytes().await.map_err(|e| ApiError::bad_request(e.to_string()))?;
                if data.len() > MAX_CUSTOMER_IMAGE {
                    return Err(ApiError::bad_request("The photo is larger than 10 MB. Use a smaller one."));
                }
                image = Some(data.to_vec());
            }
            _ => {}
        }
    }

    let bytes = image.ok_or_else(|| ApiError::bad_request("Choose a photo of a card."))?;
    let features = fingerprint(bytes).await.map_err(ApiError::bad_request)?;
    // The customer's photo isn't stored anywhere
    Ok(Json(search_by_features(&state, features, "image", None, limit_of(limit))?))
}

#[derive(Deserialize)]
pub struct LinkBody {
    url: String,
    limit: Option<usize>,
}

// POST /related/link   { "url": "https://..." }
pub async fn by_link(State(state): State<AppState>, Json(body): Json<LinkBody>) -> Result<Json<RelatedResponse>, ApiError> {
    let url = body.url.trim().to_string();
    if url.is_empty() {
        return Err(ApiError::bad_request("Paste a link to a card image."));
    }
    let bytes = fetch::download_public(&url).await.map_err(ApiError::bad_request)?;
    let features = fingerprint(bytes).await.map_err(|_| {
        ApiError::bad_request(
            "That link didn't open an image. Right-click the card picture, choose \"Copy image address\", and paste that.",
        )
    })?;
    Ok(Json(search_by_features(&state, features, "link", Some(url), limit_of(body.limit))?))
}

#[derive(Deserialize)]
pub struct SuggestQuery {
    q: Option<String>,
}

// GET /skus?q=...   up to 10 SKUs that start with (then contain) the text
pub async fn suggest(State(state): State<AppState>, Query(q): Query<SuggestQuery>) -> Json<Vec<String>> {
    let text = q.q.unwrap_or_default().trim().to_lowercase();
    if text.is_empty() {
        return Json(vec![]);
    }
    let cards = state.catalog.read().unwrap();
    let mut starts: Vec<&str> = Vec::new();
    let mut contains: Vec<&str> = Vec::new();
    for c in cards.iter() {
        let sku = c.meta.sku.to_lowercase();
        if sku.starts_with(&text) {
            starts.push(&c.meta.sku);
        } else if sku.contains(&text) {
            contains.push(&c.meta.sku);
        }
    }
    starts.sort();
    contains.sort();
    Json(starts.into_iter().chain(contains).take(10).map(String::from).collect())
}
