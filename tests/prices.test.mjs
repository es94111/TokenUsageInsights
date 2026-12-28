import test from 'node:test';
import assert from 'node:assert/strict';
import {
  OFFICIAL, addFastMode, confirmer, expand, pacificMidnight, parseCopilotPage, parseGooglePage, parseOllamaPage, serialize, update, validate,
} from '../scripts/prices.mjs';

const NOW = Date.parse('2026-12-20T12:00:00Z');
const YESTERDAY = '2026-12-19T12:00:00Z';
const always = () => '官方頁面';
const never = () => null;
const flat = (input, output, read) => [{ input, output, ...(read && { cache_read: read }) }];
const offer = (current, future = []) => ({ current, future, notModeled: [] });
const book = (periods) => ({
  schema: 1, revision: 5, generated_at: YESTERDAY, models: { 'openai/gpt-x': { periods } }, aliases: {},
});

test('a price change adds a period and leaves earlier prices untouched', () => {
  const december = { from: '2026-12-01T08:00:00Z', rates: flat(1, 10), source: '公告' };
  const { book: next, report } = update(book([december]), { 'openai/gpt-x': offer(flat(1, 5)) }, always, NOW);
  const [first, second, ...rest] = next.models['openai/gpt-x'].periods;
  assert.deepEqual(first, december);
  assert.deepEqual(rest, []);
  assert.deepEqual(second.rates, flat(1, 5));
  assert.equal(second.from, '2026-12-20T12:00:00Z');
  assert.deepEqual(second.uncertain, [YESTERDAY, '2026-12-20T12:00:00Z']);
  assert.equal(next.revision, 6);
  assert.deepEqual(report.changed, ['openai/gpt-x']);
});

test('nothing changes when the prices are the same', () => {
  const { book: next, report } = update(book([{ rates: flat(1, 10) }]), { 'openai/gpt-x': offer(flat(1, 10)) }, never, NOW);
  assert.equal(next.revision, 5);
  assert.equal(next.generated_at, '2026-12-20T12:00:00Z');
  assert.deepEqual(report, { changed: [], added: [], held: [], unconfirmed: [] });
});

test('unconfirmed or implausible changes keep the old price until a person accepts them', () => {
  const start = book([{ rates: flat(1, 10, 0.1) }]);
  for (const [rates, confirm] of [
    [flat(1, 5, 0.1), never],
    [flat(1, 0, 0.1), always],
    [flat(1, 100, 0.1), always],
    [flat(1, 10, 2), always],
  ]) {
    const held = update(start, { 'openai/gpt-x': offer(rates) }, confirm, NOW);
    assert.deepEqual(held.book.models, start.models);
    assert.equal(held.report.held.length, 1);
    const accepted = update(start, { 'openai/gpt-x': offer(rates) }, confirm, NOW, true);
    assert.deepEqual(accepted.book.models['openai/gpt-x'].periods.map((p) => p.rates), [flat(1, 10, 0.1), rates]);
  }
});

test('announced future prices may be corrected until they start', () => {
  const later = (output) => ({ from: '2027-01-01T08:00:00Z', rates: flat(1, output), source: 'models.dev' });
  const start = book([{ rates: flat(1, 5) }, later(10)]);
  const { book: next } = update(start, { 'openai/gpt-x': offer(flat(1, 5), [later(8)]) }, never, NOW);
  assert.deepEqual(next.models['openai/gpt-x'].periods, [{ rates: flat(1, 5) }, later(8)]);

  // 生效之後，同一個時段就成為歷史。
  const after = Date.parse('2027-01-02T12:00:00Z');
  const { report } = update(next, { 'openai/gpt-x': offer(flat(1, 8)) }, never, after);
  assert.deepEqual(report.changed, []);
});

const DAY = 24 * 3_600_000;
const official = (input, output, read, more = {}) => ({
  openai: new Map([['gpt x', { name: 'gpt-x', input: { now: input }, output: { now: output }, cached: { now: read }, ...more }]]),
});

test('a change confirmed days later starts when it was first seen', () => {
  const start = book([{ rates: flat(1, 10) }]);
  const feed = { 'openai/gpt-x': offer(flat(1, 5)) };
  const seen = [YESTERDAY, '2026-12-20T12:00:00Z'];
  const first = update(start, feed, never, NOW);
  assert.deepEqual(first.pending, { 'openai/gpt-x': { seen, rates: flat(1, 5) } });
  const second = update(first.book, feed, never, NOW + DAY, false, first.pending);
  assert.deepEqual(second.pending, first.pending);
  const { book: next, pending } = update(second.book, feed, always, NOW + 4 * DAY, false, second.pending);
  const added = next.models['openai/gpt-x'].periods.at(-1);
  assert.equal(added.from, seen[1]);
  assert.deepEqual(added.uncertain, seen);
  assert.deepEqual(pending, {});
  // 價格檔不放待確認的紀錄。
  assert.equal(second.book.pending, undefined);
});

test('a second change while waiting does not start on the day of the first', () => {
  const start = book([{ rates: flat(2, 10) }]);
  const first = update(start, { 'openai/gpt-x': offer(flat(3, 12)) }, never, NOW);
  const later = { 'openai/gpt-x': offer(flat(4, 20)) };
  const { book: next } = update(first.book, later, always, NOW + 4 * DAY, false, first.pending);
  assert.equal(next.models['openai/gpt-x'].periods.at(-1).from, '2026-12-24T12:00:00Z');
});

test('an announced price that starts while a change waits keeps the periods in order', () => {
  const planned = { from: '2026-12-22T08:00:00Z', rates: flat(4, 20), source: 'models.dev' };
  const start = book([{ rates: flat(2, 10) }, planned]);
  const first = update(start, { 'openai/gpt-x': offer(flat(3, 12), [planned]) }, never, NOW);
  const { book: next } = update(first.book, { 'openai/gpt-x': offer(flat(3, 12)) }, always, NOW + 4 * DAY, false, first.pending);
  assert.deepEqual(next.models['openai/gpt-x'].periods.map((period) => period.from), [undefined, planned.from, '2026-12-24T12:00:00Z']);
  validate(next, first.book, NOW + 4 * DAY);
});

test('a price that only changed on the official page is reported', () => {
  const start = book([{ rates: flat(2, 10, 0.1) }]);
  const confirm = confirmer(official(4, 20, 0.2), {});
  for (const feed of [{ 'openai/gpt-x': offer(flat(2, 10, 0.1)) }, {}]) {
    const { book: next, report } = update(start, feed, confirm, NOW);
    assert.deepEqual(next.models, start.models);
    assert.deepEqual(report.held.map((held) => held.to), [flat(4, 20, 0.2)]);
    const accepted = update(start, feed, confirm, NOW, true).book;
    assert.deepEqual(accepted.models['openai/gpt-x'].periods.at(-1).rates, flat(4, 20, 0.2));
  }
});

test('every listed price is checked against the official page', () => {
  const usual = { input: 2, output: 10, cache_read: 0.1, cache_write: { '30m': 2.5 } };
  const long = { min_prompt_tokens: 272_001, input: 4, output: 15, cache_read: 0.2, cache_write: { '30m': 5 } };
  const { min_prompt_tokens: _, ...listedLong } = long;
  const confirm = confirmer(official(2, 10, 0.1, { rates: [usual, { long: true, ...listedLong }] }), {});
  const start = book([{ rates: [usual, long] }]);
  for (const wrong of [
    [{ ...usual, cache_write: { '30m': 5 } }, long],
    [usual, { ...long, input: 12, output: 45 }],
    [{ input: 2, output: 10, cache_write: { '30m': 2.5 } }, long],
    [usual],
  ]) {
    const { book: next, report } = update(start, { 'openai/gpt-x': offer(wrong) }, confirm, NOW);
    assert.deepEqual(next.models, start.models, JSON.stringify(wrong));
    assert.deepEqual(report.changed, []);
  }
});

test('a fast price for long prompts is only kept when it is announced', () => {
  const usual = { input: 2, output: 10, cache_read: 0.1 };
  const long = { min_prompt_tokens: 272_001, input: 4, output: 15, cache_read: 0.2 };
  const fast = { mode: 'fast', input: 4, output: 20, cache_read: 0.2 };
  const guessed = { mode: 'fast', min_prompt_tokens: 272_001, input: 8, output: 30, cache_read: 0.4 };
  const { min_prompt_tokens: _, ...listedLong } = long;
  const confirm = confirmer(official(2, 10, 0.1, { rates: [usual, { long: true, ...listedLong }, fast] }), {});
  const feed = { 'openai/gpt-x': offer([usual, long, fast, guessed]) };
  const start = book([{ rates: [usual] }]);
  const added = update({ ...start, models: {} }, feed, confirm, NOW);
  assert.deepEqual(added.report.added, ['openai/gpt-x']);
  assert.deepEqual(added.book.models['openai/gpt-x'].periods[0].rates, [usual, long, fast]);
  // 已經發布的那一列保持不變。
  const known = book([{ rates: [usual, long, fast, guessed] }]);
  assert.deepEqual(update(known, feed, confirm, NOW).book.models, known.models);
});

test('prices without a second source follow the base price or wait', () => {
  const rates = (input, output, write, long) => [
    { input, output, cache_write: { default: write } }, { min_prompt_tokens: 200_001, input: long, output: output * 2 },
  ];
  const start = book([{ rates: rates(2, 10, 2.5, 4) }]);
  const changed = (next) => update(start, { 'openai/gpt-x': offer(next) }, always, NOW).report.changed.length;
  assert.equal(changed(rates(1, 5, 1.25, 2)), 1);
  // 只有一部分改變是正常的，但改變的比例不同就要確認。
  assert.equal(changed(rates(1, 5, 2.5, 2)), 1);
  assert.equal(changed(rates(1, 5, 2, 2)), 0);
  assert.equal(changed(rates(2, 10, 2.5, 6)), 0);
});

test('an announced price far from the current one waits for a person', () => {
  const start = book([{ rates: flat(2, 10) }]);
  const plan = (input, output) => ({ 'openai/gpt-x': offer(flat(2, 10), [{ from: '2027-01-01T08:00:00Z', rates: flat(input, output), source: 'models.dev' }]) });
  assert.equal(update(start, plan(6, 30), never, NOW).report.held.length, 1);
  assert.deepEqual(update(start, plan(4, 20), never, NOW).report.changed, ['openai/gpt-x']);
  // 官方頁面也寫了同樣的預告價格。
  const page = { openai: new Map([['gpt x', { name: 'gpt-x', input: { now: 2, after: 6 }, output: { now: 10, after: 30 } }]]) };
  assert.deepEqual(update(start, plan(6, 30), confirmer(page, {}), NOW).report.changed, ['openai/gpt-x']);
});

test('a file that every dashboard would reject is not published', () => {
  const start = book([{ rates: flat(1, 10) }, { from: '2026-12-01T00:00:00Z', rates: flat(1, 5) }]);
  const [first, second] = start.models['openai/gpt-x'].periods;
  validate(start, start, NOW);
  for (const periods of [[first], [{ rates: flat(2, 10) }, second], [first, second, { ...second, from: '2026-11-01T00:00:00Z' }], [first, { ...second, rates: [{ ...flat(1, 5)[0], mode: 'fast' }] }]]) {
    assert.throws(() => validate(book(periods), start, NOW), JSON.stringify(periods));
  }
});

test('a second row for long prompts is not mistaken for the base price', () => {
  const md = `## Model pricing

| Model | Base input tokens | 5m cache writes | 1h cache writes | Cache hits and refreshes | Output tokens |
| :---- | :---- | :---- | :---- | :---- | :---- |
| Claude Haiku 5.5 (for prompts up to 100,000 tokens) | $0.10 / MTok | $0.125 / MTok | $0.20 / MTok | $0.01 / MTok | $0.50 / MTok |
| Claude Haiku 5.5 (for prompts over 100,000 tokens) | $0.50 / MTok | $0.625 / MTok | $1 / MTok | $0.05 / MTok | $2.50 / MTok |

## Next
`;
  const [{ rates }] = [...OFFICIAL.anthropic[1](md).values()];
  assert.deepEqual(rates.map(({ long, input, cache_write: write }) => [long, input, write['1h']]), [[undefined, 0.1, 0.2], [true, 0.5, 1]]);
});

test('the official pages list long prompts, fast mode and cache writes', () => {
  const md = `### Standard pricing data

| Model | Short context input | Short context output | Short context cached input | Short context 30m write | Long context input | Long context output |
| --- | --- | --- | --- | --- | --- | --- |
| gpt-x (<272K context length) | $2.00 | $10.00 | $0.10 | $2.50 | $4.00 | $15.00 |

### Fast pricing data

| Model | Short context input | Short context output | Long context input | Long context output |
| --- | --- | --- | --- | --- |
| gpt-x | $4.00 | $20.00 | - | - |

### Batch pricing data
| gpt-x | $1.00 | $5.00 | - | - |
`;
  const { rates } = OFFICIAL.openai[1](md).get('gpt x') ?? [...OFFICIAL.openai[1](md).values()][0];
  assert.deepEqual(rates, [
    { input: 2, output: 10, cache_read: 0.1, cache_write: { '30m': 2.5 } }, { long: true, input: 4, output: 15 },
    { mode: 'fast', input: 4, output: 20 },
  ]);
});

test('every price in a change is checked, not only the base price', () => {
  const start = book([{ rates: flat(1, 10, 0.1) }]);
  const [base] = flat(1, 10, 0.1);
  for (const rates of [
    [{ ...base, cache_write: { default: 125 } }],
    [base, { ...base, min_prompt_tokens: 200_001, input: 200 }],
    [base, { ...base, min_prompt_tokens: 200_001, cache_read: 5 }],
  ]) {
    const { report } = update(start, { 'openai/gpt-x': offer(rates) }, always, NOW);
    assert.equal(report.held.length, 1, JSON.stringify(rates));
  }
  const usual = [{ ...base, cache_write: { '5m': 1.25, '1h': 2 } }, { ...base, min_prompt_tokens: 200_001, input: 2, output: 15 }];
  assert.deepEqual(update(start, { 'openai/gpt-x': offer(usual) }, always, NOW).report.changed, ['openai/gpt-x']);
  // 已公告的未來價格也一樣。
  const later = { from: '2027-01-01T08:00:00Z', rates: flat(100, 1000, 10), source: 'models.dev' };
  const { book: next, report } = update(start, { 'openai/gpt-x': offer(flat(1, 10, 0.1), [later]) }, always, NOW);
  assert.equal(report.held.length, 1);
  assert.equal(next.models['openai/gpt-x'].periods.length, 1);
});

test('new models need a second source and removed models keep their prices', () => {
  const start = book([{ rates: flat(1, 10) }]);
  assert.deepEqual(update(start, { 'openai/gpt-y': offer(flat(2, 4)) }, never, NOW).report.unconfirmed, ['openai/gpt-y']);
  const { book: next } = update(start, { 'openai/gpt-y': offer(flat(2, 4)) }, always, NOW);
  assert.deepEqual(Object.keys(next.models), ['openai/gpt-x', 'openai/gpt-y']);
  assert.deepEqual(next.models['openai/gpt-y'].periods[0].uncertain, ['2020-01-01T00:00:00Z', '2026-12-20T12:00:00Z']);
});

test('conditions expand to modes, prompt sizes, weekday peaks and announced dates', () => {
  const cost = {
    text: {
      input: {
        price: 2, cache: { read: 0.1, write: { '30m': 2.5 } },
        overrides: [{ when: { context: { gt: 272000 } }, price: 4, cache: { read: 0.2, write: { '30m': 5 } } }],
      },
      output: { price: 10, overrides: [{ when: { context: { gt: 272000 } }, price: 15 }] },
    },
    multipliers: [
      { when: { service_tier: { equals: 'priority' } }, factor: { text: 2 } },
      { when: { batch: { equals: true } }, factor: { text: 0.5 } },
      { when: { not: { region: { equals: 'global' } } }, factor: { text: 1.1 } },
    ],
  };
  assert.deepEqual(expand(cost, NOW), {
    current: [
      { input: 2, output: 10, cache_read: 0.1, cache_write: { '30m': 2.5 } },
      { min_prompt_tokens: 272001, input: 4, output: 15, cache_read: 0.2, cache_write: { '30m': 5 } },
      { mode: 'fast', input: 4, output: 20, cache_read: 0.2, cache_write: { '30m': 5 } },
      { mode: 'fast', min_prompt_tokens: 272001, input: 8, output: 30, cache_read: 0.4, cache_write: { '30m': 10 } },
    ],
    future: [],
    notModeled: [],
  });

  const promotion = {
    text: { input: { price: 1.5 }, output: { price: 7.5 } },
    multipliers: [{ when: { date: { lt: '2027-01-01' } }, factor: { text: 0.5 } }],
  };
  const { current, future } = expand(promotion, NOW);
  assert.deepEqual(current, flat(0.75, 3.75));
  assert.deepEqual(future.map(({ from, rates }) => [from, rates]), [['2027-01-01T08:00:00Z', flat(1.5, 7.5)]]);
  // 太平洋時間還是 12/31 時，仍然是特價。
  assert.deepEqual(expand(promotion, Date.parse('2027-01-01T07:59:00Z')).current, flat(0.75, 3.75));

  const window = (from, to) => ({ all: [{ utc_hours: { gte: from } }, { utc_hours: { lt: to } }] });
  const peak = expand({
    text: { input: { price: 0.15 }, output: { price: 0.6 } },
    multipliers: [{
      when: { utc_days: { in: ['mon', 'tue'] }, any: [window('01:00', '04:00'), window('06:00', '10:00')], not: { holiday: { equals: 'CN' } } },
      factor: 2,
    }],
  }, NOW);
  assert.deepEqual(peak.current, [
    { input: 0.15, output: 0.6 },
    { weekday_hours_utc: [[1, 4], [6, 10]], input: 0.3, output: 1.2 },
  ]);
  assert.deepEqual(peak.notModeled, ['holiday']);
});

test('the official page wins over other sources', () => {
  const entry = { name: 'Claude Opus 5.6', input: { now: 4 }, output: { now: 20 }, cached: { now: 0.2 } };
  const official = { anthropic: new Map([['claude opus 5.6', entry]]) };
  const perToken = (input, output) => ({ input_cost_per_token: input / 1e6, output_cost_per_token: output / 1e6 });
  const confirm = confirmer(official, { 'claude-opus-5-6': perToken(5, 25), 'claude-old': perToken(3, 15) });
  assert.equal(confirm('anthropic/claude-opus-5-6', flat(4, 20, 0.2)), '官方頁面');
  assert.equal(confirm('anthropic/claude-opus-5-6', flat(5, 25)), null);
  assert.equal(confirm('anthropic/claude-old', flat(3, 15)), 'LiteLLM');
  assert.equal(confirm('anthropic/claude-new', flat(3, 15)), null);
});

test('fast mode comes from the official page when the feed leaves it out', () => {
  const page = `### Fast mode pricing

| Model | Input | Output |
| ----- | ----- | ----- |
| Claude Opus 5.6 | $8 USD / MTok | $40 USD / MTok |
| Claude Opus 5.5 | $9 USD / MTok | $45 USD / MTok |
`;
  const base = { input: 4, output: 20, cache_read: 0.2, cache_write: { '5m': 5, '1h': 8 } };
  const listed = [base, { mode: 'fast', input: 8, output: 40 }];
  const feed = { 'anthropic/claude-opus-5-6': offer([base]), 'anthropic/claude-opus-5-5': offer(structuredClone(listed)) };
  addFastMode(feed, page);
  assert.deepEqual(feed['anthropic/claude-opus-5-6'].current, [
    base, { mode: 'fast', input: 8, output: 40, cache_read: 0.4, cache_write: { '5m': 10, '1h': 16 } },
  ]);
  assert.deepEqual(feed['anthropic/claude-opus-5-5'].current, listed);
});

test('the Copilot page confirms prices despite thresholds, spacer rows and footnotes', () => {
  const official = { 'github-copilot': parseCopilotPage(`## Pricing tables

### OpenAI

| Model       | Tier         | Threshold (input tokens) | Input | Cached input | Cache write | Output |
| ----------- | ------------ | ------------------------ | ----: | -----------: | ----------: | -----: |
|             |              |                          |       |              |             |        |
| GPT-6.2 Sol | Default      | ≤ 272K                   | $2.00 |        $0.10 |       $2.50 | $10.00 |
|             |              |                          |       |              |             |        |
| GPT-6.2 Sol | Long context | > 272K                   | $4.00 |        $0.20 |       $5.00 | $15.00 |

### Microsoft

| Model                         | Input | Cached input | Output |
| ----------------------------- | ----: | -----------: | -----: |
| MAI Code 2[^mai-code-2-promo] | $0.50 |       $0.025 |  $2.50 |
`) };
  const confirm = confirmer(official, {});
  assert.equal(confirm('github-copilot/gpt-6.2-sol', flat(2, 10, 0.1)), '官方頁面');
  assert.equal(confirm('github-copilot/gpt-6.2-sol', flat(4, 15, 0.2)), null);
  assert.equal(confirm('github-copilot/mai-code-2', flat(0.5, 2.5, 0.025)), '官方頁面');
});

test('announcement dates mean midnight in Pacific time', () => {
  assert.equal(new Date(pacificMidnight('2026-12-01')).toISOString(), '2026-12-01T08:00:00.000Z');
  assert.equal(new Date(pacificMidnight('2026-08-21')).toISOString(), '2026-08-21T07:00:00.000Z');
});

test('the Google page is read from its HTML tables', () => {
  const row = (label, price) => `<tr>\n<td>\n\n${label}\n\n</td>\n<td>\n\nFree of charge\n\n</td>\n<td>\n\n${price}\n\n</td>\n</tr>`;
  const table = (rows) => `<table>\n<tbody>\n${rows.join('\n')}\n</tbody>\n</table>`;
  const promotion = (now, later) => `$${now} through December 31, 2026.   \n$${later} starting January 1, 2027.`;
  const md = [
    '## Gemini 3.8 Flash {#gemini-3.8-flash}', '', 'Standard', '',
    table([
      row('Input price', promotion('0.75', '1.50')),
      row('Output price (including thinking tokens)', promotion('3.75', '7.50')),
      row('Context caching price', promotion('0.075', '0.15')),
    ]),
    '', 'Batch', '', table([row('Input price', '$0.375'), row('Output price', '$1.875')]),
    '## Pricing for tools', '', 'No table here.',
  ].join('\n');
  const prices = parseGooglePage(md);
  assert.deepEqual([...prices.values()].map(({ name, input, output, cached }) => [name, input.now, output.now, cached.now]), [
    ['Gemini 3.8 Flash', 0.75, 3.75, 0.075],
  ]);
});

test('the Ollama page uses the off-peak row as the base price', () => {
  const row = (name, ...prices) => `<tr>\n<td class="a"><a href="/library/x">${name}</a></td>${prices.map((p) => `<td class="b">${p}</td>`).join('')}</tr>`;
  const html = [
    row('clef', '$0.24', '–', '–'),
    row('deepseek-v4.1-flash', '$0.30', '$0.006', '$1.20'),
    row('deepseek-v4.1-flash (Off-Peak)', '$0.15', '$0.003', '$0.60'),
  ].join('');
  const prices = [...parseOllamaPage(html).values()].map(({ name, input, output, cached }) => [name, input.now, output.now, cached.now]);
  assert.deepEqual(prices, [['deepseek-v4.1-flash', 0.15, 0.6, 0.003]]);
});

test('the published file keeps one model per line and round-trips', () => {
  const start = book([{ rates: flat(1, 10) }]);
  const text = serialize({ ...start, aliases: { x: 'openai/gpt-x' } });
  assert.deepEqual(JSON.parse(text), { ...start, aliases: { x: 'openai/gpt-x' } });
  assert.equal(text.split('\n').filter((line) => line.startsWith('"openai/')).length, 1);
});
