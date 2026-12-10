//! Download song lyrics from the web. Port of FreeShow
//! `src/electron/utils/LyricSearch.ts` (Genius, Ultimate Guitar, Letras, Hymnary).
//! FreeShow shows the results for the user to pick; [`find_lyrics`] picks the best
//! title/artist match itself so imports can build songs without a prompt.

use std::time::Duration;

use serde_json::Value;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricResult {
    /// "Genius", "Ultimate Guitar", "Letras" or "Hymnary".
    pub source: &'static str,
    pub key: String,
    pub artist: String,
    pub title: String,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(BROWSER_UA)
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default()
}

async fn fetch(client: &reqwest::Client, url: &str) -> anyhow::Result<String> {
    let response = client
        .get(url)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .send()
        .await?;
    anyhow::ensure!(response.status().is_success(), "HTTP {}", response.status());
    Ok(response.text().await?)
}

fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Search all four sources at once (FreeShow `LyricSearch.search`).
pub async fn search(artist: &str, title: &str) -> Vec<LyricResult> {
    let client = client();
    let (genius, ug, letras, hymnary) = tokio::join!(
        search_genius(&client, artist, title),
        search_ultimate_guitar(&client, artist, title),
        search_letras(&client, title),
        search_hymnary(&client, title),
    );
    [genius, ug, letras, hymnary]
        .into_iter()
        .flat_map(Result::unwrap_or_default)
        .collect()
}

/// Lyrics text for one search result (FreeShow `LyricSearch.get`). Empty when none.
pub async fn get(result: &LyricResult) -> String {
    let client = client();
    let text = match result.source {
        "Genius" => fetch(&client, &result.key)
            .await
            .map(|html| genius_lyrics(&html)),
        "Ultimate Guitar" => fetch(&client, &result.key)
            .await
            .map(|html| ug_lyrics(&html)),
        "Letras" => fetch(
            &client,
            &format!("https://www.letras.mus.br/{}", result.key),
        )
        .await
        .map(|html| lyric_from_html(&html, r#"<div class="lyric-original">"#)),
        "Hymnary" => fetch(&client, &format!("https://hymnary.org/text/{}", result.key))
            .await
            .map(|html| {
                lyric_from_html_any(
                    &html,
                    &[r#"<div property="text">"#, "<div property='text'>"],
                )
            }),
        _ => Ok(String::new()),
    };
    text.unwrap_or_default()
}

/// Search, rank by title (and artist when known), and return the first result
/// with real lyrics: at least four lines of text.
pub async fn find_lyrics(title: &str, artist: Option<&str>) -> Option<(LyricResult, String)> {
    let artist = artist.unwrap_or_default();
    let results = search(artist, title).await;
    for result in rank(results, title, artist) {
        let lyrics = get(&result).await;
        if lyrics
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('['))
            .count()
            >= 4
        {
            return Some((result, lyrics));
        }
    }
    None
}

fn key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Best matches first; results whose title doesn't match are dropped. Ties keep
/// FreeShow's source order (Genius, Ultimate Guitar, Letras, Hymnary).
pub fn rank(results: Vec<LyricResult>, title: &str, artist: &str) -> Vec<LyricResult> {
    let wanted = key(title);
    let artist = key(artist);
    let mut scored: Vec<(i32, usize, LyricResult)> = results
        .into_iter()
        .enumerate()
        .filter_map(|(order, result)| {
            let found = key(&result.title);
            let title_score = if found == wanted {
                3
            } else if !found.is_empty()
                && !wanted.is_empty()
                && (found.contains(&wanted) || wanted.contains(&found))
            {
                1
            } else {
                return None;
            };
            let by = key(&result.artist);
            let artist_score = if !artist.is_empty()
                && !by.is_empty()
                && (by.contains(&artist) || artist.contains(&by))
            {
                2
            } else {
                0
            };
            Some((title_score + artist_score, order, result))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, result)| result).collect()
}

// GENIUS

async fn search_genius(
    client: &reqwest::Client,
    artist: &str,
    title: &str,
) -> anyhow::Result<Vec<LyricResult>> {
    let query = if artist.is_empty() {
        title.to_string()
    } else {
        format!("{title} {artist}")
    };
    let text = fetch(
        client,
        &format!(
            "https://genius.com/api/search/multi?per_page=5&q={}",
            encode(&query)
        ),
    )
    .await?;
    Ok(genius_results(&serde_json::from_str(&text)?))
}

fn genius_results(json: &Value) -> Vec<LyricResult> {
    let sections = json["response"]["sections"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let Some(section) = sections.iter().find(|s| s["type"] == "song") else {
        return Vec::new();
    };
    section["hits"]
        .as_array()
        .map(|hits| {
            hits.iter()
                .take(3)
                .filter_map(|hit| {
                    let song = &hit["result"];
                    Some(LyricResult {
                        source: "Genius",
                        key: song["url"].as_str()?.to_string(),
                        artist: song["primary_artist"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        title: song["title"].as_str().unwrap_or_default().to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `(full, inner)` byte ranges of every `<div ... attr ...>` with balanced nesting.
fn balanced_divs<'a>(html: &'a str, attr: &str) -> Vec<(&'a str, &'a str)> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = lower[from..].find("<div") {
        let start = from + rel;
        let Some(open_end) = lower[start..].find('>').map(|e| start + e + 1) else {
            break;
        };
        from = open_end;
        if !html[start..open_end].contains(attr) {
            continue;
        }
        let mut depth = 1;
        let mut cursor = open_end;
        while depth > 0 {
            let next_open = lower[cursor..].find("<div").map(|p| cursor + p);
            let next_close = lower[cursor..].find("</div").map(|p| cursor + p);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    depth += 1;
                    cursor = o + 4;
                }
                (_, Some(c)) => {
                    depth -= 1;
                    if depth == 0 {
                        let close_end = lower[c..].find('>').map_or(lower.len(), |e| c + e + 1);
                        out.push((&html[start..close_end], &html[open_end..c]));
                    }
                    cursor = c + 5;
                }
                _ => break,
            }
        }
    }
    out
}

fn genius_lyrics(html: &str) -> String {
    let raw = balanced_divs(html, r#"data-lyrics-container="true""#)
        .into_iter()
        .map(|(_, inner)| {
            balanced_divs(inner, r#"data-exclude-from-selection="true""#)
                .into_iter()
                .fold(inner.to_string(), |text, (full, _)| {
                    text.replacen(full, "", 1)
                })
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = decode_entities(&strip_tags(&replace_br(&raw)));
    // FreeShow strips a "N Contributors ... Lyrics" header; only look near the top so
    // a lyric that says "lyrics" isn't cut.
    let head_len = text.char_indices().nth(400).map_or(text.len(), |(i, _)| i);
    let head = text[..head_len].to_lowercase();
    let cut = ["contributors", "contributor", "read more", "lyrics"]
        .iter()
        .filter_map(|marker| head.rfind(marker).map(|i| i + marker.len()))
        .max()
        .filter(|_| head.contains("contributor") || head.contains("lyrics"));
    let text = cut.map_or(text.as_str(), |i| &text[i..]);
    tidy_labels(text.trim())
}

/// `[Chorus: Artist]` → `[Chorus]`, and drop Genius's "You might also like"/"Embed".
fn tidy_labels(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let line = line.trim();
            line != "You might also like"
                && !(line.ends_with("Embed")
                    && line
                        .trim_end_matches("Embed")
                        .chars()
                        .all(|c| c.is_ascii_digit()))
        })
        .map(|line| {
            let trimmed = line.trim();
            match trimmed
                .strip_prefix('[')
                .and_then(|l| l.strip_suffix(']'))
                .and_then(|l| l.split_once(':'))
            {
                Some((label, _)) => format!("[{}]", label.trim()),
                None => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ULTIMATE GUITAR

async fn search_ultimate_guitar(
    client: &reqwest::Client,
    artist: &str,
    title: &str,
) -> anyhow::Result<Vec<LyricResult>> {
    let html = fetch(
        client,
        &format!(
            "https://www.ultimate-guitar.com/search.php?title={}&type=300",
            encode(title)
        ),
    )
    .await?;
    Ok(ug_results(&html, artist))
}

fn ug_store(html: &str) -> Option<Value> {
    let marker = html.find("js-store")?;
    let rest = &html[marker..];
    let attr = rest.find("data-content=")? + "data-content=".len();
    let quote = rest[attr..].chars().next()?;
    let body = &rest[attr + 1..];
    let end = body.find(quote)?;
    serde_json::from_str(&decode_entities(&body[..end])).ok()
}

fn ug_results(html: &str, artist: &str) -> Vec<LyricResult> {
    let Some(store) = ug_store(html) else {
        return Vec::new();
    };
    let Some(results) = store["store"]["page"]["data"]["results"].as_array() else {
        return Vec::new();
    };
    let artist = artist.to_lowercase();
    results
        .iter()
        .filter(|r| {
            r["type"].as_str().is_none_or(|t| t.to_lowercase() != "pro")
                && r.get("marketing_type").is_none()
        })
        .filter(|r| {
            artist.is_empty()
                || r["artist_name"]
                    .as_str()
                    .is_some_and(|a| a.to_lowercase().contains(&artist))
        })
        .take(3)
        .filter_map(|r| {
            let url = r["tab_url"].as_str().or(r["url"].as_str())?.to_string();
            Some(LyricResult {
                source: "Ultimate Guitar",
                key: url,
                artist: r["artist_name"]
                    .as_str()
                    .or(r["artist"].as_str())
                    .unwrap_or_default()
                    .to_string(),
                title: r["song_name"]
                    .as_str()
                    .or(r["title"].as_str())
                    .unwrap_or_default()
                    .to_string(),
            })
        })
        .collect()
}

fn ug_lyrics(html: &str) -> String {
    let Some(store) = ug_store(html) else {
        return String::new();
    };
    let Some(content) = store["store"]["page"]["data"]["tab_view"]["wiki_tab"]["content"].as_str()
    else {
        return String::new();
    };
    let mut text = content.replace("\r\n", "\n");
    for tag in ["[ch]", "[/ch]", "[tab]", "[/tab]"] {
        text = text.replace(tag, "").replace(&tag.to_uppercase(), "");
    }
    decode_entities(
        &text
            .lines()
            .map(|l| l.trim_start_matches([' ', '\t']))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

// LETRAS

async fn search_letras(client: &reqwest::Client, title: &str) -> anyhow::Result<Vec<LyricResult>> {
    let data = fetch(
        client,
        &format!("https://solr.sscdn.co/letras/m1/?q={}", encode(title)),
    )
    .await?;
    Ok(letras_results(&data))
}

fn letras_results(data: &str) -> Vec<LyricResult> {
    let body = data.trim().trim_start_matches("LetrasSug(");
    let body = body
        .strip_suffix(");")
        .or_else(|| body.strip_suffix(')'))
        .unwrap_or(body);
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    json["response"]["docs"]
        .as_array()
        .map(|docs| {
            docs.iter()
                .filter(|d| d["id"].as_str().is_some_and(|id| id.starts_with("mus")))
                .filter_map(|d| {
                    Some(LyricResult {
                        source: "Letras",
                        key: format!("{}/{}", d["dns"].as_str()?, d["url"].as_str()?),
                        artist: d["art"].as_str().unwrap_or_default().to_string(),
                        title: d["txt"].as_str().unwrap_or_default().to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

// HYMNARY

async fn search_hymnary(client: &reqwest::Client, title: &str) -> anyhow::Result<Vec<LyricResult>> {
    let url = format!(
        "https://hymnary.org/search?qu=%20tuneTitle%3A{}%20media%3Atext%20in%3Atexts&export=csv",
        encode(title)
    );
    Ok(hymnary_results(&fetch(client, &url).await?))
}

fn hymnary_results(csv: &str) -> Vec<LyricResult> {
    parse_csv(csv)
        .into_iter()
        .skip(1)
        .filter(|row| row.len() >= 7)
        .take(3)
        .map(|row| LyricResult {
            source: "Hymnary",
            key: row[4].clone(),
            artist: row[6].clone(),
            title: row[0].clone(),
        })
        .collect()
}

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = vec![Vec::new()];
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => rows.last_mut().unwrap().push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                rows.last_mut().unwrap().push(std::mem::take(&mut field));
                rows.push(Vec::new());
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !rows.last().unwrap().is_empty() {
        rows.last_mut().unwrap().push(field);
    }
    rows.retain(|row| !(row.len() == 1 && row[0].is_empty()) && !row.is_empty());
    rows
}

// SHARED HTML HELPERS

fn replace_br(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tag = &rest[i..];
        let end = tag.find('>').map_or(tag.len(), |e| e + 1);
        let name = tag[1..end.saturating_sub(1)]
            .trim()
            .trim_end_matches('/')
            .trim()
            .to_ascii_lowercase();
        if name == "br" {
            out.push('\n');
        } else {
            out.push_str(&tag[..end]);
        }
        rest = &tag[end..];
    }
    out.push_str(rest);
    out
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let entity = &after[..e];
            let c = if let Some(hex) = entity.strip_prefix("#x").or(entity.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = entity.strip_prefix('#') {
                dec.parse().ok().and_then(char::from_u32)
            } else {
                match entity.to_ascii_lowercase().as_str() {
                    "amp" => Some('&'),
                    "apos" | "lsquo" | "rsquo" => Some('\''),
                    "nbsp" => Some(' '),
                    "quot" | "ldquo" | "rdquo" => Some('"'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "ndash" | "mdash" => Some('-'),
                    "hellip" => return Some(("...".to_string(), e)),
                    _ => None,
                }
            };
            c.map(|c| (c.to_string(), e))
        });
        match decoded {
            Some((s, e)) => {
                out.push_str(&s);
                rest = &after[e + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn lyric_from_html_any(html: &str, openers: &[&str]) -> String {
    openers
        .iter()
        .map(|o| lyric_from_html(html, o))
        .find(|t| !t.is_empty())
        .unwrap_or_default()
}

/// FreeShow `getLyricFromHtml`: the first `opener ... </div>` block as plain lines.
fn lyric_from_html(html: &str, opener: &str) -> String {
    let Some(start) = html.find(opener) else {
        return String::new();
    };
    let Some(len) = html[start..].find("</div>") else {
        return String::new();
    };
    let mut result = replace_br(&html[start..start + len + "</div>".len()]);
    result = result.replace("\n\n", "\n").replace("\n\r\n", "\n");
    result = result.replace("</p>", "\n\n");
    result = result.replace("\n\n\n", "\n\n").replace("\n\r\n\n", "\n\n");
    result = strip_tags(&result).replace("&#39;", "'");
    let mut lines: Vec<&str> = result.split('\n').collect();
    lines.pop(); // FreeShow: "remove source"
    lines
        .iter()
        .map(|line| {
            let digits = line
                .trim_start()
                .chars()
                .take_while(char::is_ascii_digit)
                .count();
            let rest = &line.trim_start()[digits..];
            if digits > 0 && rest.starts_with(char::is_whitespace) {
                rest.trim()
            } else {
                line.trim()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(source: &'static str, title: &str, artist: &str) -> LyricResult {
        LyricResult {
            source,
            key: title.into(),
            artist: artist.into(),
            title: title.into(),
        }
    }

    #[test]
    fn ranks_exact_titles_and_matching_artists_first() {
        let results = vec![
            result("Genius", "Way Maker (Live)", "Leeland"),
            result("Genius", "Waymaker", "Sinach"),
            result("Ultimate Guitar", "Way Maker", "Leeland"),
            result("Letras", "Something Else", "Sinach"),
        ];
        let ranked = rank(results, "Way Maker", "Leeland");
        assert_eq!(
            ranked
                .iter()
                .map(|r| (r.source, r.artist.as_str()))
                .collect::<Vec<_>>(),
            [
                ("Ultimate Guitar", "Leeland"),
                ("Genius", "Leeland"),
                ("Genius", "Sinach")
            ]
        );
    }

    #[test]
    fn reads_genius_lyrics_containers() {
        let html = r#"<div data-lyrics-container="true" class="x"><div data-exclude-from-selection="true"><span>12 Contributors</span>Way Maker Lyrics</div>[Verse 1: Sinach]<br/>You are here<br>Moving in our midst<br/><div>I worship &amp; You</div></div><p>footer</p><div data-lyrics-container="true">[Chorus]<br/>Way maker</div>"#;
        assert_eq!(
            genius_lyrics(html),
            "[Verse 1]\nYou are here\nMoving in our midst\nI worship & You\n[Chorus]\nWay maker"
        );
    }

    #[test]
    fn reads_ultimate_guitar_store() {
        let content = "[Verse 1]\\r\\n  [ch]G[/ch]   [ch]D[/ch]\\r\\n  You are here";
        let html = format!(
            r#"<div class="js-store" data-content="{{&quot;store&quot;:{{&quot;page&quot;:{{&quot;data&quot;:{{&quot;tab_view&quot;:{{&quot;wiki_tab&quot;:{{&quot;content&quot;:&quot;{content}&quot;}}}},&quot;results&quot;:[{{&quot;type&quot;:&quot;Pro&quot;,&quot;tab_url&quot;:&quot;p&quot;}},{{&quot;type&quot;:&quot;Chords&quot;,&quot;tab_url&quot;:&quot;https://tabs/x&quot;,&quot;artist_name&quot;:&quot;Leeland&quot;,&quot;song_name&quot;:&quot;Way Maker&quot;}}]}}}}}}}}"></div>"#
        );
        assert_eq!(ug_lyrics(&html), "[Verse 1]\nG   D\nYou are here");
        let results = ug_results(&html, "leeland");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "https://tabs/x");
    }

    #[test]
    fn reads_hymnary_and_letras_pages() {
        let html = "<div property=\"text\"><p>1 Amazing grace! how sweet the sound<br>\nThat saved a wretch like me!</p><p>2 'Twas grace that taught<br>\nmy heart to fear,</p></div>";
        assert_eq!(lyric_from_html_any(html, &[r#"<div property="text">"#]), "Amazing grace! how sweet the sound\nThat saved a wretch like me!\n\n'Twas grace that taught\nmy heart to fear,");
        let csv = "title,a,b,c,textAuthNumber,d,author\n\"Amazing Grace, How Sweet\",x,y,z,amazinggrace,w,\"John Newton\"\nshort,row\n";
        assert_eq!(
            hymnary_results(csv),
            [LyricResult {
                source: "Hymnary",
                key: "amazinggrace".into(),
                artist: "John Newton".into(),
                title: "Amazing Grace, How Sweet".into()
            }]
        );
        let sug = r#"LetrasSug({"response":{"docs":[{"id":"art1"},{"id":"mus2","dns":"leeland","url":"way-maker","art":"Leeland","txt":"Way Maker"}]}});"#;
        assert_eq!(letras_results(sug)[0].key, "leeland/way-maker");
    }
}
