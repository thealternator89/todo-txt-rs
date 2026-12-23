use gpui_kit::component::ColorName;

const BADGE_PALETTE: &[ColorName] = &[
    ColorName::Blue,
    ColorName::Emerald,
    ColorName::Violet,
    ColorName::Cyan,
    ColorName::Pink,
    ColorName::Amber,
    ColorName::Indigo,
    ColorName::Teal,
    ColorName::Orange,
    ColorName::Fuchsia,
    ColorName::Sky,
    ColorName::Green,
];

fn fnv1a_lower(prefix: u8, value: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    hash ^= u64::from(prefix);
    hash = hash.wrapping_mul(0x0100_0000_01b3);
    for byte in value.bytes() {
        hash ^= u64::from(byte.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn palette_color(prefix: u8, value: &str) -> ColorName {
    let idx = (fnv1a_lower(prefix, value) as usize) % BADGE_PALETTE.len();
    BADGE_PALETTE[idx]
}

/// Returns a deterministic badge color for a `+project` name.
pub fn project_color(project: &str) -> ColorName {
    palette_color(b'+', project)
}

/// Returns a deterministic badge color for an `@mention` / `@context` name.
pub fn context_color(context: &str) -> ColorName {
    palette_color(b'@', context)
}

/// Returns the semantic badge color for a task priority (`A`..`Z`).
pub fn priority_color(priority: char) -> ColorName {
    match priority {
        'A' => ColorName::Red,
        'B' => ColorName::Orange,
        'C' => ColorName::Yellow,
        _ => ColorName::Blue,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn badge_colors_are_deterministic_and_case_insensitive() {
        assert_eq!(project_color("work"), project_color("work"));
        assert_eq!(project_color("Work"), project_color("work"));
        assert_eq!(context_color("Alice"), context_color("alice"));
    }

    #[test]
    fn badge_colors_distribute_across_palette() {
        let projects = ["work", "home", "infra", "todo-gui", "mobile", "finance", "ops"];
        let unique_proj: HashSet<_> = projects.iter().map(|p| project_color(p)).collect();
        assert!(unique_proj.len() >= 3);

        let contexts = ["alice", "bob", "phone", "laptop", "errands", "office", "mac"];
        let unique_ctx: HashSet<_> = contexts.iter().map(|c| context_color(c)).collect();
        assert!(unique_ctx.len() >= 3);
    }
}
