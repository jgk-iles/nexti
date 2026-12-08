//! Study loop over a real imported collection: deck counts, rendering every
//! card, answering with FSRS, undo. Lives here because it needs the importer
//! and the public fixtures.

use std::path::Path;

use nexti_core::*;
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, Store};
use time::{Duration, OffsetDateTime};

fn imported(name: &str) -> (Collection, tempfile::TempDir, OffsetDateTime) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/public")
        .join(name);
    let mut store = Store::open_in_memory().unwrap();
    let media = tempfile::tempdir().unwrap();
    import_package(&path, &mut store, media.path(), ImportOptions::default()).unwrap();
    // "Now" is an hour after the fixture's last review, so tests don't drift
    // as the calendar moves on.
    let last = store
        .reviews()
        .unwrap()
        .into_iter()
        .map(|r| r.reviewed_at)
        .max()
        .unwrap();
    let col = Collection::from_store(store, media.path().to_owned());
    (col, media, last + Duration::hours(1))
}

#[test]
fn deck_list_counts() {
    let (mut col, _media, now) = imported("sample-modern.apkg");
    let decks = col.deck_list(now).unwrap();
    let get = |n: &str| decks.iter().find(|d| d.name == n).unwrap().counts;
    let physics = get("Science::Physics");
    // 5 cards in learning (due within the hour), 1 new cloze card; the review
    // card is due in days.
    assert_eq!((physics.new, physics.learning, physics.review), (1, 5, 0));
    // Parents include their children.
    assert_eq!(get("Science"), physics);
    let vocab = get("Japanese::Vocab");
    // 6 vocab cards, one suspended.
    assert_eq!(vocab.new, 5);
    assert_eq!(
        decks
            .iter()
            .find(|d| d.name == "Japanese::Vocab")
            .unwrap()
            .depth,
        1
    );
}

#[test]
fn every_card_renders() {
    for name in ["sample-modern.apkg", "sample-legacy.apkg"] {
        let (col, _media, _) = imported(name);
        for card in col.store().cards().unwrap() {
            let r = col.render(card.id).unwrap();
            assert!(!r.is_empty(), "{name}: empty question for {:?}", card.id);
            assert!(!r.question.contains("nexti-error"), "{}", r.question);
            assert!(!r.answer.contains("nexti-error"), "{}", r.answer);
            assert!(!r.question.contains("{{"), "{}", r.question);
        }
        let all: Vec<_> = col
            .store()
            .cards()
            .unwrap()
            .into_iter()
            .map(|c| col.render(c.id).unwrap())
            .collect();
        assert!(
            all.iter()
                .any(|r| r.answer.contains("<ruby><rb>猫</rb><rt>ねこ</rt></ruby>"))
        );
        assert!(all.iter().any(|r| r.answer.contains("<math")));
        assert!(all.iter().any(|r| r.question.contains(r#"class="cloze""#)));
        assert!(
            all.iter()
                .any(|r| r.answer.contains(r#"data-sound="neko.mp3""#))
        );
    }
}

#[test]
fn study_answer_and_undo() {
    let (mut col, _media, now) = imported("sample-modern.apkg");
    let physics = col
        .store()
        .decks()
        .unwrap()
        .into_iter()
        .find(|d| d.name == "Science::Physics")
        .unwrap()
        .id;
    let first = col.next_card(physics, now).unwrap().unwrap();
    assert_eq!(first.card.state, CardState::Learning);
    assert_eq!(first.counts.learning, 5);
    assert!(first.intervals.iter().all(|(_, s)| !s.is_empty()));
    let reviews_before = col.store().count("revlog").unwrap();

    let answer = col
        .answer(first.card.id, Rating::Good, now, Actor::User, 4_000)
        .unwrap();
    assert_eq!(col.store().count("revlog").unwrap(), reviews_before + 1);
    let stored = col.card(first.card.id).unwrap();
    assert_eq!(stored, answer.card);
    assert_eq!(stored.reps, first.card.reps + 1);

    // Work through the deck: always ends, and every answer is logged.
    let mut answered = 1;
    let mut t = now;
    while let Some(next) = col.next_card(physics, t).unwrap() {
        col.answer(next.card.id, Rating::Good, t, Actor::User, 1_000)
            .unwrap();
        answered += 1;
        t += Duration::seconds(5);
        assert!(answered < 50, "study loop did not finish");
    }
    assert_eq!(
        col.store().count("revlog").unwrap(),
        reviews_before + answered
    );

    // Undo restores the last card exactly and removes its review.
    let last = col.undo_last_answer().unwrap().unwrap();
    assert_eq!(
        col.store().count("revlog").unwrap(),
        reviews_before + answered - 1
    );
    assert!(
        col.next_card(physics, t)
            .unwrap()
            .is_some_and(|c| c.card.id == last)
    );
    let statuses: Vec<_> = col
        .store()
        .changes()
        .unwrap()
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    assert!(statuses.contains(&"undone".to_owned()));
}

#[test]
fn burying_siblings() {
    let (mut col, _media, now) = imported("sample-modern.apkg");
    // Turn on "bury new siblings" for the vocab deck's preset (the default one).
    {
        let store = col.store_mut();
        let conn = store.conn();
        let (id, json): (String, String) = conn
            .query_row(
                "SELECT id, config FROM deck_configs WHERE name = 'Default'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let mut cfg: DeckConfig = serde_json::from_str(&json).unwrap();
        cfg.bury_new_siblings = true;
        conn.execute(
            "UPDATE deck_configs SET config = ?2 WHERE id = ?1",
            (id, serde_json::to_string(&cfg).unwrap()),
        )
        .unwrap();
    }
    let vocab = col
        .store()
        .decks()
        .unwrap()
        .into_iter()
        .find(|d| d.name == "Japanese::Vocab")
        .unwrap()
        .id;
    // A vocab note whose two cards are both active.
    let cards = col.store().cards().unwrap();
    let card = cards
        .iter()
        .find(|c| {
            c.deck == vocab
                && cards
                    .iter()
                    .filter(|s| s.note == c.note)
                    .all(|s| s.queue == Queue::Active)
        })
        .unwrap()
        .clone();
    let siblings: Vec<_> = col
        .store()
        .cards()
        .unwrap()
        .into_iter()
        .filter(|c| c.note == card.note && c.id != card.id && c.queue == Queue::Active)
        .collect();
    col.answer(card.id, Rating::Good, now, Actor::User, 0)
        .unwrap();
    assert!(!siblings.is_empty());
    assert!(
        siblings
            .iter()
            .all(|c| col.card(c.id).unwrap().queue == Queue::BuriedSibling)
    );
    // Next study day they come back.
    col.deck_list(now + Duration::days(1)).unwrap();
    assert!(
        siblings
            .iter()
            .all(|c| col.card(c.id).unwrap().queue == Queue::Active)
    );
}

#[test]
fn anki_search_over_imported_collection() {
    let (col, _media, now) = imported("sample-modern.apkg");
    let count = |q: &str| col.search_cards(q, now).unwrap().len();
    assert_eq!(count(""), 13);
    assert_eq!(count("deck:Science"), count("deck:Science::Physics"));
    assert_eq!(count("deck:Japanese::Vocab"), 6);
    assert_eq!(count("is:suspended"), 1);
    assert_eq!(count("deck:Japanese -is:suspended"), 5);
    assert_eq!(count("is:new"), count("prop:reps=0"));
    assert!(count("is:learn") >= 5);
    assert_eq!(count("note:Cloze"), count("note:cloze"));
    assert!(count("note:Cloze") >= 2);
    assert_eq!(
        count("note:Cloze card:1") + count("note:Cloze -card:1"),
        count("note:Cloze")
    );
    assert_eq!(count("-flag:0"), 1);
    assert_eq!(
        count("deck:Science or deck:Japanese"),
        count("deck:Science") + 6
    );
    assert!(count("rated:30") >= 1);
    assert_eq!(count("rated:30"), count("introduced:30"));
    assert_eq!(count("nosuchwordanywhere"), 0);
    assert!(col.search_cards("(deck:Science", now).is_err());
}

#[test]
fn presets_optimizer_and_explanations() {
    let (mut col, _media, now) = imported("sample-modern.apkg");
    // Six reviews are far too few to train on: a clear error, nothing saved.
    let err = col
        .optimize_preset(None, true, Actor::User)
        .unwrap_err()
        .to_string();
    assert!(err.contains("not enough review history"), "{err}");

    // Desired retention on the Physics preset.
    let physics = col
        .store()
        .decks()
        .unwrap()
        .into_iter()
        .find(|d| d.name == "Science::Physics")
        .unwrap();
    let preset = physics.config.unwrap();
    let out = col
        .set_desired_retention(Some(preset), 0.92, Actor::User)
        .unwrap();
    assert_eq!(out.status, "applied");
    let saved = col
        .store()
        .deck_configs()
        .unwrap()
        .into_iter()
        .find(|c| c.id == preset)
        .unwrap();
    assert!((saved.desired_retention - 0.92).abs() < 1e-6);
    assert!(
        col.set_desired_retention(Some(preset), 0.5, Actor::User)
            .is_err()
    );

    // Changing the default preset (for decks without one) stores it.
    col.set_desired_retention(None, 0.85, Actor::User).unwrap();
    assert!(
        col.store()
            .deck_configs()
            .unwrap()
            .iter()
            .any(|c| c.id.0.is_nil() && (c.desired_retention - 0.85).abs() < 1e-6)
    );
    let st = col.stats(now).unwrap();
    assert!(st.targets.iter().any(|(_, r)| (*r - 0.92).abs() < 1e-6));
    assert_eq!(st.forecast.len(), 30);
    assert_eq!(
        st.cards_new + st.cards_learning + st.cards_review + st.cards_suspended,
        13
    );

    // Every card gets an explanation; a review card mentions stability.
    for card in col.store().cards().unwrap() {
        let why = col.why_due(card.id, now).unwrap();
        assert!(!why.is_empty());
        if card.state == CardState::Review && card.memory.is_some() {
            assert!(why.contains("stability"), "{why}");
        }
        if card.queue == Queue::Suspended {
            assert!(why.contains("suspended"), "{why}");
        }
    }
}

#[test]
fn review_calendar_counts_answers_by_study_day() {
    let (mut col, _media, now) = imported("sample-modern.apkg");
    let before = col.review_calendar(None, now).unwrap();
    let total_before: u32 = before.days.iter().sum();
    let card = col
        .store()
        .cards()
        .unwrap()
        .into_iter()
        .find(|c| c.state != CardState::New)
        .unwrap();
    col.answer(card.id, Rating::Good, now, Actor::User, 6_000)
        .unwrap();
    let after = col.review_calendar(None, now).unwrap();
    let today = after.today.unwrap();
    assert_eq!(after.days[today], before.days[today] + 1);
    assert_eq!(after.days.iter().sum::<u32>(), total_before + 1);
    assert_eq!(after.today_reviews, after.days[today]);
    assert!(after.today_ms >= 6_000);
    assert!(after.current_streak >= 1);
    assert!(after.longest_streak >= after.current_streak);
    // Years before the first review are clamped to it.
    let earliest = col.review_calendar(Some(1990), now).unwrap();
    assert_eq!(earliest.year, after.first_year);
}
