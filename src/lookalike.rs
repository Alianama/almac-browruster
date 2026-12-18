// Look-alike site warning (port of lookalike.js): paypa1.com, аpple.com (Cyrillic), paypal-secure-login.com, paypal.com.evil.xyz.
// Only the registrable domain (eTLD+1) is checked, so internal hosts and ordinary IDNs are left alone.

// shortcut: fixed brand list (same as lookalike.js); add a bank/SaaS brand here when needed
const BRANDS: &[(&str, &str)] = &[
    ("google", "google.com"), ("gmail", "gmail.com"), ("youtube", "youtube.com"), ("facebook", "facebook.com"),
    ("instagram", "instagram.com"), ("whatsapp", "whatsapp.com"), ("microsoft", "microsoft.com"), ("outlook", "outlook.com"),
    ("apple", "apple.com"), ("icloud", "icloud.com"), ("amazon", "amazon.com"), ("paypal", "paypal.com"), ("netflix", "netflix.com"),
    ("linkedin", "linkedin.com"), ("github", "github.com"), ("gitlab", "gitlab.com"), ("dropbox", "dropbox.com"),
    ("twitter", "twitter.com"), ("telegram", "telegram.org"), ("tiktok", "tiktok.com"), ("coinbase", "coinbase.com"),
    ("metamask", "metamask.io"), ("cloudflare", "cloudflare.com"), ("okta", "okta.com"), ("docusign", "docusign.com"),
    ("adobe", "adobe.com"), ("yahoo", "yahoo.com"), ("zoom", "zoom.us"), ("slack", "slack.com"), ("atlassian", "atlassian.com"),
    ("salesforce", "salesforce.com"), ("tokopedia", "tokopedia.com"), ("shopee", "shopee.co.id"), ("bukalapak", "bukalapak.com"),
    ("klikbca", "klikbca.com"), ("bca", "bca.co.id"), ("bankmandiri", "bankmandiri.co.id"), ("gojek", "gojek.com"),
];
const OFFICIAL: &[&str] = &["tiktokv.com"];
const RISKY: &[&str] = &["login", "signin", "secure", "verify", "verification", "account", "update", "support", "wallet", "auth", "security", "billing", "recovery", "help"];

fn confusable(c: char) -> char {
    match c {
        '0' | 'ο' | 'о' => 'o',
        '1' | 'i' | '|' | 'і' | 'ӏ' | 'ι' => 'l',
        '3' | 'е' | 'ε' => 'e',
        '5' | 'ѕ' => 's',
        'а' | 'α' => 'a',
        'р' | 'ρ' => 'p',
        'с' => 'c',
        'у' => 'y',
        'х' => 'x',
        'ј' => 'j',
        'ԁ' => 'd',
        'ɡ' => 'g',
        'һ' => 'h',
        'ԛ' => 'q',
        'ԝ' => 'w',
        'ν' => 'v',
        'κ' => 'k',
        'τ' => 't',
        c => c,
    }
}

fn skeleton(s: &str) -> String {
    let s: String = s.to_lowercase().chars().filter(|&c| c != '-').map(confusable).collect();
    s.replace("rn", "m").replace("vv", "w")
}

// Damerau edit distance, anything above 1 is reported as 2
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return 2;
    }
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + (a[i - 1] != b[j - 1]) as usize);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

fn has_word(label: &str, word: &str) -> bool {
    label.split('-').any(|p| p == word)
}

fn non_latin(c: char) -> bool {
    ('\u{0370}'..='\u{03FF}').contains(&c) || ('\u{0400}'..='\u{052F}').contains(&c)
}

/// host (ASCII/punycode) -> None, or Some((unicode host shown, official domain imitated, "" = unknown))
pub fn lookalike(host: &str) -> Option<(String, String)> {
    if !host.contains('.') || host.contains(':') || host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let domain = psl::domain_str(host)?;
    let suffix = psl::suffix_str(host)?;
    let label = domain.strip_suffix(suffix)?.trim_end_matches('.');
    if label.is_empty() || OFFICIAL.contains(&domain) {
        return None;
    }
    let shown = idna::domain_to_unicode(host).0;
    let ulabel = idna::domain_to_unicode(label).0;
    let sub = host.strip_suffix(domain).unwrap_or("").trim_end_matches('.');
    let sk = skeleton(&ulabel);
    for &(brand, official) in BRANDS {
        if label == brand || domain == official {
            continue;
        }
        let fake = sk == skeleton(brand)
            || (brand.len() >= 6 && !brand.contains(ulabel.as_str()) && distance(&ulabel, brand) == 1)
            || (has_word(&ulabel, brand) && RISKY.iter().any(|w| has_word(&ulabel, w) || (*w == "signin" && ulabel.contains("sign-in"))))
            || sub.split('.').collect::<Vec<_>>().windows(2).any(|w| w[0] == brand && ["com", "net", "org"].contains(&w[1]));
        if fake {
            return Some((shown, official.to_string()));
        }
    }
    if shown != host
        && shown.split('.').any(|l| l.chars().any(non_latin) && (l.chars().any(|c| c.is_ascii_lowercase()) || skeleton(l).is_ascii()))
    {
        return Some((shown, String::new()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::lookalike;

    #[test]
    fn catches_fakes_and_spares_real_sites() {
        for fake in ["paypa1.com", "g00gle.com", "rnicrosoft.com", "xn--pple-43d.com", "paypal-secure-login.com", "paypal.com.evil.xyz", "gooogle.com"] {
            assert!(lookalike(fake).is_some(), "{fake} should warn");
        }
        for ok in ["google.com", "google.co.id", "mail.google.com", "icloud.com", "cloud.com", "github.kantor.local", "xn--mnchen-3ya.de", "tiktokv.com", "192.168.1.1"] {
            assert!(lookalike(ok).is_none(), "{ok} should pass");
        }
        assert_eq!(lookalike("paypa1.com").unwrap().1, "paypal.com");
    }
}
