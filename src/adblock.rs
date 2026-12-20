// Ad & tracker blocker: the same filter lists Brave ships, converted to WebKit content rule lists. WebKit blocks natively
// inside the network process, so there is no per-request Rust callback and no slowdown on the page.
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, SystemTime};

const LISTS: &[&str] = &[
    "https://easylist.to/easylist/easylist.txt",
    "https://easylist.to/easylist/easyprivacy.txt",
    "https://ublockorigin.github.io/uAssets/filters/filters.txt",
    "https://ublockorigin.github.io/uAssets/filters/privacy.txt",
    "https://ublockorigin.github.io/uAssets/filters/badware.txt",
    "https://ublockorigin.github.io/uAssets/filters/quick-fixes.txt",
    "https://ublockorigin.github.io/uAssets/filters/unbreak.txt",
    "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-specific.txt",
    "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-unbreak.txt",
    "https://raw.githubusercontent.com/ABPindo/indonesianadblockrules/master/subscriptions/abpindo.txt",
];
pub const RULES_ID: &str = "almac-adblock"; // compiled lists are almac-adblock-0, -1, ...
const CACHE: &str = "adblock-rules-v3.json"; // v3: drops the bogus rules from lone exceptions (see generic_selectors)
const MAX_RULES: usize = 145_000; // WebKit refuses a list above 150k rules

// YouTube inserts ads server-side; blocking there only triggers the "ad blocker" wall (same exception as the Electron version)
const ALLOW_YOUTUBE: &str = r#"{"trigger":{"url-filter":".*","if-domain":["*youtube.com"]},"action":{"type":"ignore-previous-rules"}}"#;

/// WebKit JSON rule lists (one per content rule list), rebuilt from the filter lists at most once a week.
/// None = no network and no cached copy yet.
pub fn rules_json(dir: &Path) -> Option<Vec<String>> {
    for old in ["adblock-rules.json", "adblock-rules-v2.json"] {
        let _ = std::fs::remove_file(dir.join(old)); // v1: EasyList only; v2: hid every <svg> (redtube.com#@#svg)
    }
    let cache = dir.join(CACHE);
    let fresh = std::fs::metadata(&cache)
        .and_then(|m| m.modified())
        .is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < Duration::from_secs(7 * 86400));
    let read_cache = || std::fs::read_to_string(&cache).ok().and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok());
    if fresh {
        if let Some(rules) = read_cache() {
            return Some(split(rules));
        }
    }
    let mut set = adblock::lists::FilterSet::new(true);
    let mut got = 0;
    let mut generic = std::collections::HashSet::new();
    for url in LISTS {
        match ureq::get(*url).call().and_then(|mut r| r.body_mut().with_config().limit(20 << 20).read_to_string()) {
            Ok(text) => {
                generic.extend(generic_selectors(&text));
                set.add_filter_list(text, Default::default());
                got += 1;
            }
            Err(e) => eprintln!("adblock: could not download {url}: {e}"),
        }
    }
    // a half-downloaded set would drop unbreak exceptions and break sites: keep last week's rules instead
    if got < LISTS.len() {
        if let Some(rules) = read_cache() {
            return Some(split(rules));
        }
        if got == 0 {
            return None;
        }
    }
    let (rules, _) = set.into_content_blocking().ok()?;
    let rules: Vec<Value> = rules.iter().filter_map(|r| serde_json::to_value(r).ok()).filter(|r| !bogus(r, &generic)).collect();
    if got == LISTS.len() {
        crate::store::write_atomic(&cache, serde_json::to_string(&rules).ok()?.as_bytes()).ok();
    }
    Some(split(rules))
}

// adblock-rust turns a lone exception like `redtube.com#@#svg` into "hide svg everywhere except redtube.com".
// A real hide-everywhere-except rule comes from a generic `##sel` / `~site##sel` line, so keep only those.
fn generic_selectors(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().filter_map(|l| {
        let (domains, sel) = l.split_once("##")?;
        domains.split(',').all(|d| d.is_empty() || d.starts_with('~')).then(|| sel.trim().to_string())
    })
}
fn bogus(r: &Value, generic: &std::collections::HashSet<String>) -> bool {
    let (a, t) = (&r["action"], &r["trigger"]);
    a["type"] == "css-display-none" && t["if-domain"].is_null() && !t["unless-domain"].is_null()
        && a["selector"].as_str().is_some_and(|s| !generic.contains(s))
}

// Scriptlets (small scripts that defuse anti-adblock and strip ads from page data), the part WebKit rules cannot do.
// Taken prebuilt from uBlock Origin Lite: its default rulesets + Indonesian list, run in every page's main frame.
const UBOL_DIR: &str = "chromium/rulesets/scripting/scriptlet/main";
const UBOL_FILES: &[&str] = &["scriptlet-begin.js", "ublock-filters.js", "easyprivacy.js", "ublock-badware.js", "idn-0.js", "scriptlet-end.js"];
const SCRIPTLETS_CACHE: &str = "adblock-scriptlets.js";

/// Scriptlet bundle, refreshed weekly. None = never downloaded and no network.
pub fn scriptlets(dir: &Path) -> Option<String> {
    let cache = dir.join(SCRIPTLETS_CACHE);
    let fresh = std::fs::metadata(&cache)
        .and_then(|m| m.modified())
        .is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < Duration::from_secs(7 * 86400));
    let cached = || std::fs::read_to_string(&cache).ok();
    if fresh {
        return cached();
    }
    let get = |url: &str| ureq::get(url).call().and_then(|mut r| r.body_mut().with_config().limit(8 << 20).read_to_string());
    // every file from one commit: the rule tables point into the function list of scriptlet-begin.js by index
    let sha = get("https://api.github.com/repos/uBlockOrigin/uBOL-home/commits/main").ok()
        .and_then(|b| serde_json::from_str::<Value>(&b).ok()?["sha"].as_str().map(String::from))
        .filter(|s| s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit()));
    let Some(sha) = sha else { return cached() };
    let mut files = vec![];
    for f in UBOL_FILES {
        match get(&format!("https://raw.githubusercontent.com/uBlockOrigin/uBOL-home/{sha}/{UBOL_DIR}/{f}")) {
            Ok(js) => files.push(js),
            Err(e) => { eprintln!("adblock: could not download scriptlets {f}: {e}"); return cached(); }
        }
    }
    let Some(js) = bundle(&files) else { eprintln!("adblock: scriptlet files do not match, keeping the old ones"); return cached() };
    crate::store::write_atomic(&cache, js.as_bytes()).ok();
    Some(js)
}

/// Joins the files if they all belong to one build (same secret id passed to every part).
fn bundle(files: &[String]) -> Option<String> {
    let id = |js: &str| js.rfind("})(\"").map(|i| js[i..].split('"').nth(1).unwrap_or("").to_string());
    let first = id(files.first()?)?;
    (first.len() > 10 && files.iter().all(|f| id(f).as_deref() == Some(first.as_str()))).then(|| files.join("\n;\n"))
}

/// Init script for one tab: the bundle, skipped on YouTube (own handling) and on sites where the user paused blocking.
pub fn scriptlet_script(bundle: &str, paused: &[String]) -> String {
    let paused = serde_json::to_string(paused).unwrap_or_else(|_| "[]".into());
    format!("(() => {{ const h = location.hostname; if (/(^|\\.)youtube(-nocookie)?\\.com$/.test(h) || {paused}.some(s => h === s || h.endsWith('.' + s))) return;\ntry {{\n{bundle}\n}} catch (e) {{ console.warn('Almac scriptlets:', e) }}\n}})()")
}

/// WebKit applies an exception (ignore-previous-rules) only to earlier rules of the same list, so every chunk
/// carries all exceptions after its blocking rules, then the YouTube exception last.
fn split(rules: Vec<Value>) -> Vec<String> {
    let youtube: Value = serde_json::from_str(ALLOW_YOUTUBE).unwrap();
    let (allow, block): (Vec<Value>, Vec<Value>) = rules.into_iter().partition(|r| r["action"]["type"] == "ignore-previous-rules");
    let room = MAX_RULES.saturating_sub(allow.len() + 1).max(1);
    block
        .chunks(room)
        .map(|c| {
            let mut list: Vec<&Value> = c.iter().chain(&allow).collect();
            list.push(&youtube);
            serde_json::to_string(&list).unwrap()
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub mod wk {
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_foundation::{NSError, NSString};
    use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore};

    pub type List = Retained<WKContentRuleList>;

    fn store() -> Option<Retained<WKContentRuleListStore>> {
        unsafe { WKContentRuleListStore::defaultStore(MainThreadMarker::new().expect("main thread")) }
    }
    fn id(i: usize) -> Retained<NSString> {
        NSString::from_str(&format!("{}-{i}", super::RULES_ID))
    }

    /// Lists compiled on an earlier launch (loaded in milliseconds): almac-adblock-0, -1, ... up to the first gap.
    pub fn lookup(done: impl Fn(Vec<List>) + 'static) {
        use std::{cell::RefCell, rc::Rc};
        fn next(i: usize, got: Rc<RefCell<Vec<List>>>, done: Rc<dyn Fn(Vec<List>)>) {
            let Some(store) = store() else { return done(got.take()) };
            let block = RcBlock::new(move |list: *mut WKContentRuleList, _err: *mut NSError| match unsafe { Retained::retain(list) } {
                Some(l) => { got.borrow_mut().push(l); next(i + 1, got.clone(), done.clone()) }
                None => done(got.take()),
            });
            unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&id(i)), Some(&block)) };
        }
        next(0, Default::default(), Rc::new(done));
    }

    /// Compiles every chunk; `done` gets all lists, or nothing if WebKit rejected one (the old lists stay in use).
    pub fn compile(chunks: Vec<String>, done: impl Fn(Vec<List>) + 'static) {
        let Some(store) = store() else { return done(vec![]) };
        let n = chunks.len();
        // drop leftovers so lookup() stops after the new chunks (old v1 id included)
        for old in [id(n), NSString::from_str(super::RULES_ID)] {
            let noop = RcBlock::new(|_: *mut NSError| {});
            unsafe { store.removeContentRuleListForIdentifier_completionHandler(Some(&old), Some(&noop)) };
        }
        let got = std::rc::Rc::new(std::cell::RefCell::new((vec![None::<List>; n], 0usize, false)));
        let done = std::rc::Rc::new(done);
        for (i, json) in chunks.iter().enumerate() {
            let (got, done) = (got.clone(), done.clone());
            let block = RcBlock::new(move |list: *mut WKContentRuleList, err: *mut NSError| {
                if let Some(e) = unsafe { err.as_ref() } {
                    eprintln!("adblock: WebKit rejected rule list {i}: {}", e.localizedDescription());
                }
                let mut g = got.borrow_mut();
                g.0[i] = unsafe { Retained::retain(list) };
                g.1 += 1;
                if g.1 == n {
                    let all: Option<Vec<List>> = g.0.iter().cloned().collect();
                    drop(g);
                    eprintln!("adblock: {} rule lists compiled", all.as_ref().map_or(0, Vec::len));
                    done(all.unwrap_or_default());
                }
            });
            unsafe {
                store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                    Some(&id(i)),
                    Some(&NSString::from_str(json)),
                    Some(&block),
                )
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lone_exception_does_not_hide_everywhere() {
        let text = "redtube.com#@#svg\n~foo.com##.real-ad\n";
        let mut set = adblock::lists::FilterSet::new(true);
        set.add_filter_list(text.into(), Default::default());
        let (rules, _) = set.into_content_blocking().unwrap();
        let generic: std::collections::HashSet<String> = generic_selectors(text).collect();
        let kept: Vec<String> = rules.iter().map(|r| serde_json::to_value(r).unwrap()).filter(|r| !bogus(r, &generic))
            .filter_map(|r| r["action"]["selector"].as_str().map(String::from)).collect();
        assert!(!kept.iter().any(|s| s == "svg"), "{kept:?}");
        assert!(kept.iter().any(|s| s == ".real-ad"), "{kept:?}");
    }

    #[test]
    fn split_repeats_exceptions_in_every_chunk() {
        let block = |n: usize| serde_json::json!({"trigger": {"url-filter": format!("ad{n}")}, "action": {"type": "block"}});
        let allow = serde_json::json!({"trigger": {"url-filter": "ok"}, "action": {"type": "ignore-previous-rules"}});
        let mut rules: Vec<Value> = (0..MAX_RULES + 10).map(block).collect();
        rules.insert(5, allow.clone());
        let chunks: Vec<Vec<Value>> = split(rules).iter().map(|s| serde_json::from_str(s).unwrap()).collect();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks.iter().map(|c| c.len() - 2).sum::<usize>(), MAX_RULES + 10); // every block rule kept once
        for c in &chunks {
            assert!(c.len() <= MAX_RULES);
            assert_eq!(c[c.len() - 2], allow); // exceptions after the blocks
            assert_eq!(c.last().unwrap()["trigger"]["if-domain"][0], "*youtube.com");
        }
    }

    #[test]
    fn bundle_needs_one_build() {
        let part = |id: &str| format!("(function(x) {{ }})(\"{id}\");\nvoid 0;");
        let ok = [part("a05782b8-d754-4cc6"), part("a05782b8-d754-4cc6")];
        assert!(bundle(&ok).unwrap().contains(";\n("));
        assert!(bundle(&[part("a05782b8-d754-4cc6"), part("ffff0000-0000-0000")]).is_none());
        let js = scriptlet_script("ran()", &["example.com".into()]);
        assert!(js.contains(r#"["example.com"].some"#) && js.contains("ran()"));
    }

    // network: cargo test --release -- --ignored real_scriptlets --nocapture
    #[test]
    #[ignore]
    fn real_scriptlets() {
        let dir = std::env::temp_dir().join("almac-adblock-test");
        std::fs::create_dir_all(&dir).unwrap();
        let js = scriptlets(&dir).unwrap();
        println!("scriptlets: {} KB", js.len() / 1024);
        std::fs::write(dir.join("tab-script.js"), scriptlet_script(&js, &[])).unwrap();
    }

    // network: cargo test --release -- --ignored real_lists --nocapture
    #[test]
    #[ignore]
    fn real_lists() {
        let dir = std::env::temp_dir().join("almac-adblock-test");
        std::fs::create_dir_all(&dir).unwrap();
        let chunks = rules_json(&dir).unwrap();
        for c in &chunks {
            let v: Vec<Value> = serde_json::from_str(c).unwrap();
            println!("chunk: {} rules", v.len());
            assert!(v.len() <= 150_000);
        }
    }
}
