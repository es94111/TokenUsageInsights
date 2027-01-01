use super::matcher::PriceIndex;
use super::*;
use serde_json::json;

fn at(time: &str) -> DateTime<Utc> {
    time.parse().unwrap()
}

/// 使用官方公告過的數字，不連網也不使用真實用量。
fn index() -> PriceIndex {
    let flat = |input: f64, read: f64, output: f64| json!({"periods": [{"rates": [{"input": input, "cache_read": read, "output": output}]}]});
    let claude = |input: f64, read: f64, output: f64, fast: bool| {
        let rate = |mode: &str, factor: f64| {
            json!({"mode": mode, "input": input * factor, "cache_read": read * factor,
                "output": output * factor,
                "cache_write": {"5m": input * factor * 1.25, "1h": input * factor * 2.0}})
        };
        let mut rates = vec![rate("standard", 1.0)];
        if fast {
            rates.push(rate("fast", 2.0));
        }
        json!({"periods": [{"rates": rates}]})
    };
    let gpt = |input: f64, read: f64, output: f64| {
        json!([
            {"input": input, "cache_read": read, "output": output,
                "cache_write": {"30m": input * 1.25, "12h": input * 2.5}},
            {"min_prompt_tokens": 272_001, "input": input * 2.0, "cache_read": read * 2.0,
                "output": output * 1.5, "cache_write": {"30m": input * 2.5, "12h": input * 5.0}},
            {"mode": "fast", "input": input * 2.0, "cache_read": read * 2.0,
                "output": output * 2.0}
        ])
    };
    let book = json!({
        "schema": 1, "revision": 7, "generated_at": "2026-12-27T00:00:00Z",
        "models": {
            "anthropic/claude-opus-5": claude(5.0, 0.5, 25.0, true),
            "anthropic/claude-opus-5-5": claude(4.0, 0.2, 20.0, true),
            "anthropic/claude-opus-5-6": claude(4.0, 0.2, 20.0, false),
            "anthropic/claude-sonnet-4-5": claude(3.0, 0.3, 15.0, false),
            "anthropic/claude-haiku-4-5-20251001": claude(1.0, 0.1, 5.0, false),
            "openai/gpt-5.6-sol": {"periods": [
                {"rates": gpt(5.0, 0.5, 30.0)},
                {"from": "2026-08-21T07:00:00Z", "rates": gpt(4.0, 0.4, 20.0)},
                {"from": "2026-12-01T08:00:00Z",
                    "uncertain": ["2026-11-30T00:00:00Z", "2026-12-01T11:00:00Z"],
                    "rates": gpt(5.0, 0.5, 30.0)}
            ]},
            "openai/gpt-5.6-luna": {"periods": [{"rates": gpt(0.2, 0.02, 1.2)}]},
            "openai/gpt-6-astra": {"periods": [{"rates": gpt(10.0, 1.0, 50.0)}]},
            "openai/gpt-6.2-sol": {"periods": [{"rates": gpt(2.0, 0.1, 10.0)}]},
            "openai/gpt-5.1-codex-max": flat(1.25, 0.125, 10.0),
            "openai/gpt-4o": flat(2.5, 1.25, 10.0),
            "google/gemini-4-carbon": flat(4.0, 0.2, 20.0),
            "google/gemini-4-hydrogen": flat(1.5, 0.075, 7.5),
            "xai/grok-4.7": {"periods": [{"rates": [
                {"input": 2.0, "cache_read": 0.5, "output": 6.0},
                {"min_prompt_tokens": 200_000, "input": 4.0, "cache_read": 1.0, "output": 12.0},
                {"mode": "fast", "input": 4.0, "cache_read": 1.0, "output": 12.0}
            ]}]},
            "xai/grok-code-fast-1": flat(0.2, 0.02, 1.5),
            "zai/glm-5.3-flash": {"periods": [
                {"rates": [{"input": 0.075, "cache_read": 0.015, "output": 0.25}]},
                {"from": "2026-09-09T16:00:00Z",
                    "rates": [{"input": 0.15, "cache_read": 0.03, "output": 0.5}]}
            ]},
            "github-copilot/gpt-5.6-sol": flat(4.0, 0.4, 20.0),
            "ollama-cloud/glm-5.3-flash": flat(0.15, 0.03, 0.5),
            "ollama-cloud/deepseek-v4.1-flash:1017": {"periods": [{"rates": [
                {"input": 0.15, "cache_read": 0.003, "output": 0.6},
                {"weekday_hours_utc": [[12, 18]],
                    "input": 0.3, "cache_read": 0.006, "output": 1.2}
            ]}]},
            "cursor/composer-2.5-fast": flat(3.0, 0.5, 15.0)
        },
        "aliases": {
            "gpt-reserve": "openai/gpt-5.6-luna",
            "grok-4.7-latest": "xai/grok-4.7",
            "orchestrator-carbon": "google/gemini-4-carbon"
        }
    });
    PriceIndex::new(serde_json::from_value(book).unwrap())
}

fn usage<'a>(agent: &'a str, model: &'a str, time: &str, tokens: Tokens) -> Usage<'a> {
    Usage {
        agent,
        model,
        at: at(time),
        tokens,
        merged: false,
    }
}

const MILLION_OUTPUT: Tokens = Tokens {
    input: 0,
    output: 1_000_000,
    cache_read: 0,
    cache_write_short: 0,
    cache_write_long: 0,
};

#[test]
fn a_new_price_never_changes_what_earlier_usage_cost() {
    // 12/1 起 10 元，12/20 起特價 5 元。
    let regular =
        json!({"from": "2026-12-01T00:00:00Z", "rates": [{"input": 1.0, "output": 10.0}]});
    let special = json!({"from": "2026-12-20T00:00:00Z", "rates": [{"input": 1.0, "output": 5.0}]});
    let index = |periods: serde_json::Value| {
        let book = json!({"schema": 1, "revision": 1, "generated_at": "2026-12-27T00:00:00Z",
            "models": {"openai/gpt-x": {"periods": periods}}, "aliases": {}});
        PriceIndex::new(serde_json::from_value(book).unwrap())
    };
    let cost = |index: &PriceIndex, time: &str| {
        let charge = index.price(&usage("codex", "gpt-x", time, MILLION_OUTPUT));
        charge.map(|charge| charge.usd())
    };

    let before = index(json!([regular]));
    let after = index(json!([regular, special]));
    for time in ["2026-12-01T00:00:00Z", "2026-12-19T23:59:59Z"] {
        assert_eq!(cost(&before, time), Ok(10.0), "{time}");
        assert_eq!(cost(&after, time), Ok(10.0), "{time}");
    }
    assert_eq!(cost(&after, "2026-12-20T00:00:00Z"), Ok(5.0));
    assert_eq!(
        cost(&after, "2026-11-30T23:59:59Z"),
        Err(Unpriced::BeforeFirstPrice)
    );
}

#[test]
fn promotions_apply_only_while_they_were_announced() {
    let index = index();
    for (agent, model, time, usd, doubts) in [
        ("codex", "gpt-5.6-sol", "2026-08-20T00:00:00Z", 30.0, vec![]),
        ("codex", "gpt-5.6-sol", "2026-09-10T00:00:00Z", 20.0, vec![]),
        // 官方信件與價格頁對這一天的說法不同。
        (
            "codex",
            "gpt-5.6-sol",
            "2026-11-30T12:00:00Z",
            20.0,
            vec![Doubt::ChangeTime],
        ),
        ("codex", "gpt-5.6-sol", "2026-12-02T00:00:00Z", 30.0, vec![]),
        (
            "claude",
            "glm-5.3-flash",
            "2026-09-09T15:59:59Z",
            0.25,
            vec![Doubt::Platform],
        ),
        (
            "claude",
            "glm-5.3-flash",
            "2026-09-09T16:00:00Z",
            0.5,
            vec![Doubt::Platform],
        ),
    ] {
        let charge = index
            .price(&usage(agent, model, time, MILLION_OUTPUT))
            .unwrap();
        assert_eq!(
            (charge.usd(), charge.doubts),
            (usd, doubts),
            "{model} {time}"
        );
    }
}

#[test]
fn peak_hours_apply_on_weekdays_only() {
    let index = index();
    for (time, usd) in [
        ("2026-10-26T11:59:59Z", 0.6), // 星期一
        ("2026-10-26T12:00:00Z", 1.2),
        ("2026-10-26T17:59:59Z", 1.2),
        ("2026-10-26T18:00:00Z", 0.6),
        ("2026-10-25T12:00:00Z", 0.6), // 星期日
    ] {
        let charge = index
            .price(&usage(
                "copilot",
                "deepseek-v4.1-flash:1017",
                time,
                MILLION_OUTPUT,
            ))
            .unwrap();
        assert_eq!(charge.usd(), usd, "{time}");
        assert_eq!(charge.doubts, [Doubt::Platform]);
    }
}

#[test]
fn full_names_and_registered_aliases_are_priced() {
    let index = index();
    // 預期：鍵與每百萬輸入 token 的價格；`None` 代表未計價。
    let cases = [
        (
            "claude",
            "claude-opus-5-6",
            Some(("anthropic/claude-opus-5-6", 4.0)),
        ),
        (
            "claude",
            "claude-opus-5-6[1m] · high",
            Some(("anthropic/claude-opus-5-6", 4.0)),
        ),
        (
            "claude",
            "claude-opus-5-5-fast",
            Some(("anthropic/claude-opus-5-5", 8.0)),
        ),
        (
            "claude",
            "claude-opus-5-5-high-thinking",
            Some(("anthropic/claude-opus-5-5", 4.0)),
        ),
        (
            "claude",
            "claude-haiku-4-5-20251001",
            Some(("anthropic/claude-haiku-4-5-20251001", 1.0)),
        ),
        (
            "claude",
            "claude-sonnet-4-5-20250929",
            Some(("anthropic/claude-sonnet-4-5", 3.0)),
        ),
        ("claude", "claude-opus-5-6-fast", None),
        ("claude", "claude-opus-5-7", None),
        ("claude", "claude-opus-5-6 (secret)", None),
        ("claude", "opus", None),
        ("claude", "", None),
        (
            "pi",
            "anthropic/claude-opus-5-6",
            Some(("anthropic/claude-opus-5-6", 4.0)),
        ),
        ("pi", "somehost/claude-opus-5-6", None),
        ("codex", "gpt-6-2-sol", Some(("openai/gpt-6.2-sol", 2.0))),
        ("codex", "gpt-62-sol", None),
        (
            "codex",
            "gpt-6-astra-fast",
            Some(("openai/gpt-6-astra", 20.0)),
        ),
        (
            "codex",
            "gpt-5.1-codex-max",
            Some(("openai/gpt-5.1-codex-max", 1.25)),
        ),
        ("codex", "gpt-5.1", None),
        ("codex", "gpt-4", None),
        ("codex", "auto", None),
        (
            "codex",
            "gpt-reserve · high",
            Some(("openai/gpt-5.6-luna", 0.2)),
        ),
        ("codex", "gpt-5.6-sol", Some(("openai/gpt-5.6-sol", 5.0))),
        (
            "copilot",
            "gpt-5.6-sol",
            Some(("github-copilot/gpt-5.6-sol", 4.0)),
        ),
        (
            "antigravity",
            "Gemini 4 Hydrogen (XHigh)",
            Some(("google/gemini-4-hydrogen", 1.5)),
        ),
        (
            "antigravity",
            "gemini-4-hydrogen-xhigh",
            Some(("google/gemini-4-hydrogen", 1.5)),
        ),
        (
            "antigravity",
            "Orchestrator (Carbon)",
            Some(("google/gemini-4-carbon", 4.0)),
        ),
        ("antigravity", "Orchestrator (Neutron)", None),
        (
            "antigravity",
            "Claude Opus 5.5 (Low)",
            Some(("anthropic/claude-opus-5-5", 4.0)),
        ),
        (
            "grok",
            "Grok 4.7 Fast (Extra High)",
            Some(("xai/grok-4.7", 4.0)),
        ),
        ("grok", "grok-4.7-latest", Some(("xai/grok-4.7", 2.0))),
        (
            "grok",
            "grok-code-fast-1",
            Some(("xai/grok-code-fast-1", 0.2)),
        ),
        (
            "cursor",
            "claude-4.5-sonnet-thinking",
            Some(("anthropic/claude-sonnet-4-5", 3.0)),
        ),
        (
            "cursor",
            "composer-2.5-fast",
            Some(("cursor/composer-2.5-fast", 3.0)),
        ),
        (
            "cursor",
            "cursor-grok-4.7-high-fast",
            Some(("xai/grok-4.7", 4.0)),
        ),
        ("cursor", "default", None),
        (
            "omp",
            "ollama/glm-5.3-flash:cloud",
            Some(("ollama-cloud/glm-5.3-flash", 0.15)),
        ),
        (
            "omp",
            "glm-5.3-flash:cloud",
            Some(("ollama-cloud/glm-5.3-flash", 0.15)),
        ),
    ];
    for (agent, model, expected) in cases {
        // 只看單價，避免觸發長提示的價格。
        let tokens = Tokens {
            input: 1_000,
            ..Tokens::default()
        };
        let charge = index
            .price(&usage(agent, model, "2026-12-27T00:00:00Z", tokens))
            .ok();
        let actual = charge
            .as_ref()
            .map(|charge| (charge.key.as_str(), charge.pico_usd as f64 / 1e9));
        assert_eq!(actual, expected, "{agent} {model}");
        // 名稱可以確定；沒有記錄快取寫入是另一回事。
        let doubts = charge.map_or(Vec::new(), |charge| charge.doubts);
        assert!(
            doubts.iter().all(|doubt| *doubt == Doubt::CacheWrites),
            "{model}"
        );
    }
}

#[test]
fn guesses_are_marked_as_estimates() {
    let index = index();
    let doubts = |agent, model| {
        index
            .price(&usage(agent, model, "2026-12-27T00:00:00Z", MILLION_OUTPUT))
            .unwrap()
            .doubts
    };
    assert_eq!(doubts("codex", "gpt-4o-2024-05-13"), [Doubt::DatedVersion]);
    assert_eq!(doubts("copilot", "claude-opus-5.6"), [Doubt::Platform]);
    // 工具沒有提供的模型，要標示付費平台是推定的。
    for (agent, model, doubt) in [
        ("codex", "gpt-6.2-sol", false),
        ("codex", "claude-opus-5-5", true),
        ("claude", "claude-opus-5-6", false),
        ("claude", "glm-5.3-flash", true),
        ("antigravity", "claude-opus-5-5", false),
        ("pi", "claude-opus-5-6", true),
        ("pi", "anthropic/claude-opus-5-6", false),
    ] {
        let expected: &[_] = if doubt { &[Doubt::Platform] } else { &[] };
        assert_eq!(doubts(agent, model), expected, "{agent} {model}");
    }

    let long = Tokens {
        input: 300_000,
        ..Tokens::default()
    };
    let mut merged = usage("codex", "gpt-6.2-sol", "2026-12-27T00:00:00Z", long);
    assert_eq!(index.price(&merged).unwrap().doubts, []);
    merged.merged = true;
    assert_eq!(
        index.price(&merged).unwrap().doubts,
        [Doubt::MergedRequests]
    );
}

#[test]
fn gpt_shorthand_preserves_provider_dates_and_context_tiers() {
    let index = index();
    let charge = |agent, model, time, prompt: u64| {
        index.price(&usage(
            agent,
            model,
            time,
            Tokens {
                input: prompt - 100_000,
                cache_read: 100_000,
                output: 1_000,
                ..Tokens::default()
            },
        ))
    };
    for (time, prompt, usd) in [
        ("2026-08-10T00:00:00Z", 272_000, 0.94),
        ("2026-08-10T00:00:00Z", 272_001, 1.865_01),
        ("2026-09-10T00:00:00Z", 272_000, 0.748),
        ("2026-12-10T00:00:00Z", 272_001, 1.865_01),
    ] {
        for name in ["5.6-sol", "openai/5.6-sol", "openai-codex/5.6-sol"] {
            let found = charge("codex", name, time, prompt).unwrap();
            assert_eq!(found.key, "openai/gpt-5.6-sol");
            assert_eq!(found.usd(), usd);
        }
    }
    let date = "2026-12-10T00:00:00Z";
    for (agent, name, key) in [
        ("", "5.6-sol", "openai/gpt-5.6-sol"),
        ("copilot", "5.6-sol", "github-copilot/gpt-5.6-sol"),
        (
            "codex",
            "github-copilot/5.6-sol",
            "github-copilot/gpt-5.6-sol",
        ),
    ] {
        assert_eq!(charge(agent, name, date, 200_000).unwrap().key, key);
    }
    for name in ["google/5.6-sol", "unknown/5.6-sol", "5.6-unknown", "5.6"] {
        assert_eq!(
            charge("codex", name, date, 200_000).unwrap_err(),
            Unpriced::UnknownModel
        );
    }
    let mut book = index.book().clone();
    book.models.insert(
        "openai/gpt-5-6-sol".to_string(),
        book.models["openai/gpt-5.6-sol"].clone(),
    );
    let collision = PriceIndex::new(book);
    assert_eq!(
        collision
            .price(&usage("codex", "5.6-sol", date, MILLION_OUTPUT))
            .unwrap_err(),
        Unpriced::UnknownModel
    );
}

#[test]
fn gpt_shorthand_matches_full_name_provider_fallback_and_confidence() {
    let mut book = index().book().clone();
    book.models.remove("github-copilot/gpt-5.6-sol");
    let index = PriceIndex::new(book);
    for agent in ["copilot", "cursor", ""] {
        let charge =
            |model| index.price(&usage(agent, model, "2026-09-10T00:00:00Z", MILLION_OUTPUT));
        assert_eq!(charge("5.6-sol"), charge("gpt-5.6-sol"), "{agent}");
        assert!(charge("5.6-sol").is_ok(), "{agent}");
    }
}

#[test]
fn long_prompts_and_cache_writes_use_their_own_prices() {
    let index = index();
    let cost = |agent, model, tokens| {
        let charge = index.price(&usage(agent, model, "2026-12-27T00:00:00Z", tokens));
        charge.unwrap().usd()
    };
    let input = |input| Tokens {
        input,
        ..Tokens::default()
    };
    // OpenAI 是「超過 272K」，xAI 是「200K 以上」。
    assert_eq!(cost("codex", "gpt-6.2-sol", input(272_000)), 0.544);
    assert_eq!(cost("codex", "gpt-6.2-sol", input(272_001)), 1.088_004);
    assert_eq!(cost("grok", "grok-4.7", input(199_999)), 0.399_998);
    assert_eq!(cost("grok", "grok-4.7", input(200_000)), 0.8);

    let writes = Tokens {
        cache_write_short: 100_000,
        cache_write_long: 100_000,
        ..Tokens::default()
    };
    assert_eq!(cost("claude", "claude-opus-5-6", writes), 0.5 + 0.8);
    assert_eq!(cost("codex", "gpt-6.2-sol", writes), 0.25 + 0.5);
    // 沒有寫入價格的供應商以一般輸入計價。
    assert_eq!(cost("antigravity", "gemini-4-hydrogen", writes), 0.3);
}

#[test]
fn fast_mode_without_a_long_prompt_price_is_not_guessed() {
    let input = |input| Tokens {
        input,
        ..Tokens::default()
    };
    let price = |index: &PriceIndex, model: &str, tokens| {
        index
            .price(&usage("codex", model, "2026-12-27T00:00:00Z", tokens))
            .map(|charge| charge.usd())
    };
    // 測試用的價格表只列出短提示的快速價格。
    let index = index();
    assert_eq!(price(&index, "gpt-6.2-sol-fast", input(272_000)), Ok(1.088));
    let long = price(&index, "gpt-6.2-sol-fast", input(272_001));
    assert_eq!(long, Err(Unpriced::NoRate));
    // 內附價格檔中，官方公告過的才能使用。
    let index = PriceIndex::new(PriceBook::bundled());
    for (model, short, long) in [
        ("gpt-5.4", 5.0, Err(Unpriced::NoRate)),
        ("gpt-5.5", 12.5, Err(Unpriced::NoRate)),
        ("gpt-6.2-sol", 4.0, Ok(2.4)),
    ] {
        let model = format!("{model}-fast");
        assert_eq!(price(&index, &model, input(100_000)), Ok(short / 10.0));
        assert_eq!(price(&index, &model, input(300_000)), long, "{model}");
    }
}

#[test]
fn usage_without_recorded_cache_writes_is_an_estimate() {
    let index = PriceIndex::new(PriceBook::bundled());
    let doubts = |agent, model, cache_write_short| {
        // 對話的第一次呼叫還沒有可以讀取的快取。
        let [first, later] = [0, 1_000].map(|cache_read| {
            let tokens = Tokens {
                input: 1_000,
                cache_read,
                cache_write_short,
                ..Tokens::default()
            };
            let charge = index.price(&usage(agent, model, "2026-12-27T00:00:00Z", tokens));
            charge.unwrap().doubts
        });
        assert_eq!(first, later, "{agent} {model}");
        first
    };
    for (agent, model) in [
        ("copilot", "claude-opus-5.6"),
        ("copilot", "gpt-6.2-sol"),
        ("antigravity", "Claude Opus 5.6 (High)"),
    ] {
        assert_eq!(doubts(agent, model, 0), [Doubt::CacheWrites], "{model}");
        assert_eq!(doubts(agent, model, 1), [], "{model}");
    }
    assert_eq!(doubts("claude", "claude-opus-5-6", 0), []);
    assert_eq!(doubts("pi", "anthropic/claude-opus-5-6", 0), []);
    // Codex 會寫明是 0；這些模型的快取寫入不另外收費。
    assert_eq!(doubts("codex", "gpt-6.2-sol", 0), []);
    assert_eq!(doubts("copilot", "grok-4.7", 0), []);
}

#[test]
fn prices_keep_six_decimals_and_reject_nonsense() {
    assert_eq!(f64::from(Price::try_from(0.003_625).unwrap()), 0.003_625);
    for bad in [-1.0, f64::NAN, f64::INFINITY, 1e9, 0.000_000_1] {
        assert!(Price::try_from(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_bundled_file_carries_the_prices_that_were_announced_at_the_time() {
    let index = PriceIndex::new(PriceBook::bundled());
    let cost = |agent, model, time| {
        index
            .price(&usage(agent, model, time, MILLION_OUTPUT))
            .unwrap_or_else(|error| panic!("{agent} {model} {time}: {error:?}"))
            .usd()
    };
    for (agent, model, time, usd) in [
        ("claude", "claude-opus-5-6", "2026-12-26T00:00:00Z", 20.0),
        ("claude", "claude-opus-5", "2026-09-18T00:00:00Z", 25.0),
        ("codex", "gpt-5.6-sol", "2026-08-01T00:00:00Z", 30.0),
        ("codex", "gpt-5.6-sol", "2026-09-10T00:00:00Z", 20.0),
        ("codex", "gpt-5.6-sol", "2026-12-15T00:00:00Z", 30.0),
        ("copilot", "gpt-5.6-sol", "2026-09-02T00:00:00Z", 10.0),
        ("copilot", "gpt-5.6-sol", "2026-09-10T00:00:00Z", 20.0),
        ("codex", "gpt-5.6-luna", "2026-07-29T00:00:00Z", 6.0),
        ("codex", "gpt-5.6-luna", "2026-08-30T00:00:00Z", 1.2),
        ("claude", "glm-5.3-flash", "2026-09-08T00:00:00Z", 0.25),
        ("claude", "glm-5.3-flash", "2026-09-10T00:00:00Z", 0.5),
        (
            "antigravity",
            "Orchestrator (Carbon)",
            "2026-11-30T00:00:00Z",
            10.0,
        ),
        (
            "antigravity",
            "Orchestrator (Carbon)",
            "2026-12-02T00:00:00Z",
            20.0,
        ),
        (
            "antigravity",
            "Gemini 3.8 Flash (High)",
            "2026-12-31T00:00:00Z",
            3.75,
        ),
        (
            "antigravity",
            "Gemini 3.8 Flash (High)",
            "2027-01-02T00:00:00Z",
            7.5,
        ),
        // 星期一的離峰與尖峰。
        (
            "copilot",
            "deepseek-v4.1-flash:1017",
            "2026-10-26T03:00:00Z",
            0.6,
        ),
        (
            "copilot",
            "deepseek-v4.1-flash:1017",
            "2026-10-26T13:00:00Z",
            1.2,
        ),
        ("copilot", "minimax-m3.1-flash", "2026-10-20T13:00:00Z", 0.6),
    ] {
        assert_eq!(cost(agent, model, time), usd, "{agent} {model} {time}");
    }
}

#[test]
fn a_damaged_price_file_is_refused_as_a_whole() {
    let file = |models: serde_json::Value, aliases: serde_json::Value| {
        let book = json!({"schema": 1, "revision": 1, "generated_at": "2026-12-27T00:00:00Z",
            "models": models, "aliases": aliases});
        PriceBook::parse(&serde_json::to_vec(&book).unwrap())
    };
    let period = |from: Option<&str>| match from {
        Some(from) => json!({"from": from, "rates": [{"input": 1, "output": 2}]}),
        None => json!({"rates": [{"input": 1, "output": 2}]}),
    };
    let model = |periods: serde_json::Value| json!({"openai/x": {"periods": periods}});
    let (january, may) = (Some("2026-01-01T00:00:00Z"), Some("2026-05-01T00:00:00Z"));
    assert!(file(
        model(json!([period(None), period(january), period(may)])),
        json!({})
    )
    .is_ok());
    for bad in [
        file(model(json!([])), json!({})),
        file(model(json!([period(may), period(january)])), json!({})),
        file(model(json!([period(january), period(None)])), json!({})),
        file(
            model(json!([{"rates": [{"mode": "fast", "input": 1, "output": 2}]}])),
            json!({}),
        ),
        file(
            model(json!([{"rates": [{"input": -1, "output": 2}]}])),
            json!({}),
        ),
        file(
            model(json!([{"rates": [{"input": 1, "output": 2, "surprise": 3}]}])),
            json!({}),
        ),
        file(model(json!([period(None)])), json!({"y": "openai/missing"})),
        PriceBook::parse(b"{\"schema\": 1"),
        PriceBook::parse(b"{\"schema\": 2, \"something\": \"new\"}"),
    ] {
        assert!(bad.is_err(), "{bad:?}");
    }
}
