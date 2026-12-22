use super::*;

pub(super) fn format_usage(usage: &Usage) -> Option<String> {
    let tokens = usage.tokens;
    let total = tokens.input + tokens.output;
    let mut parts = Vec::new();
    if let Some(cost) = usage.cost_usd {
        parts.push(format!("${cost:.3}"));
    }
    if total > 0 {
        parts.push(format!("{} tokens", compact_count(total)));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub(super) fn usage_tooltip(usage: &Usage) -> String {
    let tokens = usage.tokens;
    let mut parts = Vec::new();
    if let Some(cost) = usage.cost_usd {
        parts.push(format!("Cost ${cost:.4}"));
    }
    parts.push(format!("Input {}", exact_count(tokens.input)));
    parts.push(format!("Output {}", exact_count(tokens.output)));
    if tokens.cache_read > 0 {
        parts.push(format!("Cache read {}", exact_count(tokens.cache_read)));
    }
    if tokens.cache_write > 0 {
        parts.push(format!("Cache write {}", exact_count(tokens.cache_write)));
    }
    if tokens.reasoning > 0 {
        parts.push(format!("Reasoning {}", exact_count(tokens.reasoning)));
    }
    parts.join(" · ")
}

pub(super) fn compact_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.)
    } else if count >= 1_000 {
        format!("{:.1}k", count as f64 / 1_000.)
    } else {
        count.to_string()
    }
}

pub(super) fn exact_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}
