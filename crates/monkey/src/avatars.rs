//! The approved monkey portraits: 17 openly-licensed 192x192 looping GIFs, with the
//! attribution their licences require. 01–10 are CC0-1.0 or public domain; 13–19 are
//! CC-BY and carry the exact lines from the handoff provenance.

pub const PORTRAITS: [&[u8]; 17] = [
    include_bytes!("../assets/avatars/01-ubud-macaque-eating-corn.gif"),
    include_bytes!("../assets/avatars/02-squirrel-monkey-mother-baby.gif"),
    include_bytes!("../assets/avatars/03-ubud-macaques-wrestling.gif"),
    include_bytes!("../assets/avatars/04-artis-macaque-feeding.gif"),
    include_bytes!("../assets/avatars/05-monyet-railing-climb.gif"),
    include_bytes!("../assets/avatars/06-spider-monkey-walking.gif"),
    include_bytes!("../assets/avatars/07-japanese-macaques-grooming.gif"),
    include_bytes!("../assets/avatars/08-crab-eating-macaques-pair.gif"),
    include_bytes!("../assets/avatars/09-japanese-macaque-closeup.gif"),
    include_bytes!("../assets/avatars/10-chromolithograph-monkey-banana.gif"),
    include_bytes!("../assets/avatars/13-formosan-macaque-portrait.gif"),
    include_bytes!("../assets/avatars/14-common-marmosets-duo.gif"),
    include_bytes!("../assets/avatars/15-colobus-vocalizing.gif"),
    include_bytes!("../assets/avatars/16-tufted-capuchin-call.gif"),
    include_bytes!("../assets/avatars/17-sooty-mangabey-face.gif"),
    include_bytes!("../assets/avatars/18-rhesus-macaque-ice-cream.gif"),
    include_bytes!("../assets/avatars/19-olive-baboon-face.gif"),
];

/// One shipped CC-BY portrait's required attribution.
pub struct Credit {
    /// The portrait number in the handoff (13–19).
    pub id: &'static str,
    /// The exact attribution line from the handoff provenance.
    pub line: &'static str,
}

pub const CREDITS: [Credit; 7] = [
    Credit {
        id: "13",
        line: "Formosan rock macaque (Macaca cyclopis) portrait by 林正文 (lin-chen-wen), CC BY 4.0, via iNaturalist (observation 169323959, photo 293548316): https://www.inaturalist.org/observations/169323959 — cropped/trimmed and converted to GIF.",
    },
    Credit {
        id: "14",
        line: "\"Callithrix jacchus.webm\" by Redeemer, CC BY 4.0, via Wikimedia Commons: https://commons.wikimedia.org/wiki/File:Callithrix_jacchus.webm — cropped/trimmed and converted to GIF.",
    },
    Credit {
        id: "15",
        line: "\"Colobus congoensis recorded on a video while vocalizing.webm\" by Hart JA, Amboko JD, Arenson JL, Horton ER, Coates KF, et al., CC BY 4.0, via Wikimedia Commons: https://commons.wikimedia.org/wiki/File:Colobus_congoensis_recorded_on_a_video_while_vocalizing.webm — cropped/trimmed and converted to GIF.",
    },
    Credit {
        id: "16",
        line: "\"Tufted capuchin monkey (Cebus apella).webm\" by Marko Kudjerski, CC BY 2.0, via Wikimedia Commons: https://commons.wikimedia.org/wiki/File:Tufted_capuchin_monkey_(Cebus_apella).webm — cropped/trimmed and converted to GIF.",
    },
    Credit {
        id: "17",
        line: "\"Hard-Object-Feeding-in-Sooty-Mangabeys-(Cercocebus-atys)-and-Interpretation-of-Early-Hominin-pone.0023095.s005.ogv\" by Daegling D, McGraw W, Ungar P, Pampush J, Vick A, Bitty E, CC BY 3.0, via Wikimedia Commons: https://commons.wikimedia.org/wiki/File:Hard-Object-Feeding-in-Sooty-Mangabeys-(Cercocebus-atys)-and-Interpretation-of-Early-Hominin-pone.0023095.s005.ogv — cropped/trimmed and converted to GIF.",
    },
    Credit {
        id: "18",
        line: "\"Rhesus macaque (Macaca mulatta) eating an ice cream.webm\" by Yan Mag Ryche, CC BY 3.0, via Wikimedia Commons: https://commons.wikimedia.org/wiki/File:Rhesus_macaque_(Macaca_mulatta)_eating_an_ice_cream.webm — cropped/trimmed and converted to GIF.",
    },
    Credit {
        id: "19",
        line: "\"Olive baboon (Papio anubis) follows the camera.webm\" by Benoit Chartier, CC BY 2.0, via Wikimedia Commons: https://commons.wikimedia.org/wiki/File:Olive_baboon_(Papio_anubis)_follows_the_camera.webm — cropped/trimmed and converted to GIF.",
    },
];

/// The hash slot a bot id names on its own, for a bot the daemon's list has not named yet.
pub fn portrait_index(id: &str) -> usize {
    let hash = id.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    (hash % PORTRAITS.len() as u64) as usize
}

/// Each bot's portrait slot, in the order the daemon lists the bots: the first 17 bots get
/// distinct slots starting from their id's own slot (so root, project bots and specialists
/// spread across the pool), and any further bots cycle deterministically through them.
pub fn assign_portraits<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut assigned: Vec<usize> = Vec::new();
    let mut taken = [false; PORTRAITS.len()];
    for id in ids {
        let index = assigned.len();
        if index >= PORTRAITS.len() {
            let recycled = assigned[index % PORTRAITS.len()];
            assigned.push(recycled);
            continue;
        }
        let start = portrait_index(id);
        let slot = (0..PORTRAITS.len())
            .map(|step| (start + step) % PORTRAITS.len())
            .find(|&slot| !taken[slot])
            .expect("a free portrait slot exists before the pool is exhausted");
        taken[slot] = true;
        assigned.push(slot);
    }
    assigned
}

#[cfg(test)]
mod tests {
    use super::{CREDITS, PORTRAITS, assign_portraits, portrait_index};

    #[test]
    fn embedded_portraits_are_stable_valid_gifs() {
        for id in ["quality-lead", "jo", "py-lines", "Вероника", ""] {
            assert!(portrait_index(id) < PORTRAITS.len());
            assert_eq!(portrait_index(id), portrait_index(id));
        }
        assert!(PORTRAITS.iter().all(|bytes| {
            bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
        }));
        assert_eq!(PORTRAITS.len(), 17);
    }

    #[test]
    fn assignment_is_deterministic_spread_and_cycles() {
        let ids: Vec<String> = (0..34).map(|index| format!("bot-{index:02}")).collect();
        let first = assign_portraits(ids.iter().map(String::as_str));
        let second = assign_portraits(ids.iter().map(String::as_str));
        assert_eq!(first, second, "the same bot list always assigns the same slots");
        let mut spread = first[..17].to_vec();
        spread.sort_unstable();
        assert_eq!(spread, (0..17).collect::<Vec<_>>(), "the first 17 bots cover the pool");
        assert_eq!(first[17..], first[..17], "further bots cycle through the 17");
        assert!(first.iter().all(|slot| *slot < PORTRAITS.len()));

        let sample = ["monkey", "quality-lead", "jo", "py-lines", "long-charter", "release-notes"];
        let assigned = assign_portraits(sample);
        assert_eq!(assigned, assign_portraits(sample));
        let mut distinct = assigned.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), sample.len(), "root, project and specialist bots differ");
    }

    #[test]
    fn cc_by_credits_carry_the_provenance_lines_in_full() {
        let ids: Vec<&str> = CREDITS.iter().map(|credit| credit.id).collect();
        assert_eq!(ids, ["13", "14", "15", "16", "17", "18", "19"]);
        for credit in CREDITS {
            assert!(credit.line.contains("CC BY"), "{} names its licence", credit.id);
            assert!(credit.line.contains("https://"), "{} names its source", credit.id);
            assert!(
                credit.line.ends_with("cropped/trimmed and converted to GIF."),
                "{} notes the modification",
                credit.id
            );
        }
        assert!(CREDITS[2].line.contains("Hart JA, Amboko JD, Arenson JL, Horton ER, Coates KF, et al."));
        assert!(CREDITS[4].line.contains("Daegling D, McGraw W, Ungar P, Pampush J, Vick A, Bitty E"));
    }
}
