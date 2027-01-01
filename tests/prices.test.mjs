import test from 'node:test';
import assert from 'node:assert/strict';
import {
  OFFICIAL, addFastMode, asOf, confirmer, differences, expand, latest, pacificMidnight, parseCopilotPage, parseGooglePage, parseOllamaPage, readPending,
  requireColumns, serialize, update, validate,
} from '../scripts/prices.mjs';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const NOW = Date.parse('2026-12-20T12:00:00Z');
const YESTERDAY = '2026-12-19T12:00:00Z';
const DAY = 24 * 3_600_000;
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
    const accept = (next, names) => update(held.book, { 'openai/gpt-x': offer(next) }, confirm, NOW + DAY, held.pending, names).book.models['openai/gpt-x'].periods;
    for (const names of [['all'], ['openai/gpt-x']]) assert.deepEqual(accept(rates, names).map((p) => p.rates), [flat(1, 10, 0.1), rates]);
    // 沒有指名、指名別的模型，或價格已經和看過的通知不同時，都不套用。
    assert.equal(accept(rates, []).length, 1);
    assert.equal(accept(rates, ['openai/gpt-y']).length, 1);
    assert.equal(accept(flat(1, 1000, 0.1), ['all']).length, 1);
  }
});

// 官方頁面寫的預告：到 12/31 為止是 `now`，之後是 `after`。
const promised = (now, after, until = 'December 31, 2026') => {
  const price = (field) => ({ now: now[0][field], after: after[0][field], until });
  return confirmer({ openai: new Map([['gpt x', { name: 'gpt-x', input: price('input'), output: price('output') }]]) }, {});
};
const later = (output, from = '2027-01-01T08:00:00Z') => ({ from, rates: flat(1, output), source: 'models.dev' });

test('announced future prices may be corrected until they start', () => {
  const start = book([{ rates: flat(1, 5) }, later(10)]);
  const { book: next } = update(start, { 'openai/gpt-x': offer(flat(1, 5), [later(8)]) }, promised(flat(1, 5), flat(1, 8)), NOW);
  assert.deepEqual(next.models['openai/gpt-x'].periods.map(({ from, rates }) => [from, rates]), [[undefined, flat(1, 5)], ['2027-01-01T08:00:00Z', flat(1, 8)]]);

  // 生效之後，同一個時段就成為歷史。
  const after = Date.parse('2027-01-02T12:00:00Z');
  const { report } = update(next, { 'openai/gpt-x': offer(flat(1, 8)) }, never, after);
  assert.deepEqual(report.changed, []);
});

test('an announced price that never happened is taken back', () => {
  // 上次核對是 12/31，預告 1/1 漲價，結果沒有漲或延到 2/1。
  const last = { ...book([{ rates: flat(1, 5) }, later(8)]), generated_at: '2026-12-31T12:00:00Z' };
  const after = Date.parse('2027-01-01T12:00:00Z');
  const february = later(8, '2027-02-01T08:00:00Z');
  // 頁面仍是舊價可能只是晚更新或換了寫法，隔幾天也不會自己收回；頁面換成新價後就恢復正常。
  const held = update(last, { 'openai/gpt-x': offer(flat(1, 5)) }, never, after);
  for (const [confirm, updated] of [[never], [always], [() => 'LiteLLM'], [confirmer(official(1, 5), {}), confirmer(official(1, 8), {})]]) {
    let state = { book: last, pending: {} };
    for (const day of [0, 1, 2, 40]) {
      state = update(state.book, { 'openai/gpt-x': offer(flat(1, 5)) }, confirm, after + day * DAY, state.pending);
      assert.deepEqual(state.book.models, last.models);
      assert.match(state.report.held[0].problem, day ? /又變回原價|沒有第二個來源/ : /已經到期/);
    }
    const caught = update(state.book, { 'openai/gpt-x': offer(flat(1, 8)) }, updated ?? confirm, after + 41 * DAY, state.pending);
    assert.deepEqual([caught.book.models, caught.report.held, caught.pending], [last.models, [], {}]);
  }
  // 官方頁面沒有列出的部分，只有基本價格相同不算確認。
  const write = { from: '2027-01-01T08:00:00Z', rates: [{ ...flat(1, 5)[0], cache_write: { default: 1.25 } }], source: 'models.dev' };
  const charged = { ...book([{ rates: flat(1, 5) }, write]), generated_at: '2026-12-31T12:00:00Z' };
  const dropped = update(charged, { 'openai/gpt-x': offer(flat(1, 5)) }, always, after);
  assert.deepEqual([dropped.book.models, dropped.report.held.length], [charged.models, 1]);
  // 晚幾天才由人確認時，從第一次看到的時間開始更正。
  const corrected = update(held.book, { 'openai/gpt-x': offer(flat(1, 5)) }, never, after + 3 * DAY, held.pending, ['openai/gpt-x']);
  assert.equal(corrected.book.models['openai/gpt-x'].periods.at(-1).from, '2027-01-01T12:00:00Z');
  validate(corrected.book, held.book);
  for (const [future, confirm] of [[[february], promised(flat(1, 5), flat(1, 8), 'January 31, 2027')]]) {
    const { book: next, report } = update(last, { 'openai/gpt-x': offer(flat(1, 5), future) }, confirm, after);
    assert.deepEqual(next.models['openai/gpt-x'].periods.map((period) => period.from), [undefined, ...future.map((period) => period.from)]);
    assert.deepEqual(report.held, []);
    validate(next, last);
  }
  // 核對時確實生效過的，就是歷史。剛生效不久又變回原價要由人確認，很久之後才改回來則不用。
  const settled = { ...last, generated_at: '2027-01-01T12:00:00Z' };
  const feed = { 'openai/gpt-x': offer(flat(1, 5)) };
  const soon = update(settled, feed, always, after + DAY);
  assert.deepEqual([soon.book.models, soon.report.held.length], [last.models, 1]);
  const accepted = update(soon.book, feed, always, after + 2 * DAY, soon.pending, ['openai/gpt-x']);
  for (const next of [accepted, update(settled, feed, always, after + 60 * DAY)]) {
    const rates = next.book.models['openai/gpt-x'].periods.map((period) => period.rates);
    assert.deepEqual(rates, [flat(1, 5), flat(1, 8), flat(1, 5)]);
  }
});

const official = (input, output, read, more = {}) => ({
  openai: new Map([['gpt x', { name: 'gpt-x', input: { now: input }, output: { now: output }, cached: { now: read }, ...more }]]),
});

test('a change confirmed days later starts when it was first seen', () => {
  const start = book([{ rates: flat(1, 10) }]);
  const feed = { 'openai/gpt-x': offer(flat(1, 5)) };
  const seen = [YESTERDAY, '2026-12-20T12:00:00Z'];
  const first = update(start, feed, never, NOW);
  assert.deepEqual(first.pending, { 'openai/gpt-x': { seen, rates: flat(1, 5) } });
  const second = update(first.book, feed, never, NOW + DAY, first.pending);
  assert.deepEqual(second.pending, first.pending);
  const { book: next, pending } = update(second.book, feed, always, NOW + 4 * DAY, second.pending);
  const added = next.models['openai/gpt-x'].periods.at(-1);
  assert.equal(added.from, seen[1]);
  assert.deepEqual(added.uncertain, seen);
  assert.deepEqual(pending, {});
  // 價格檔不放待確認的紀錄。
  assert.equal(second.book.pending, undefined);
});

test('a price that shows up shortly before its date still starts on that date', () => {
  const start = { ...book([{ rates: flat(2, 10) }, later(20)]), generated_at: '2026-12-30T09:37:00Z' };
  start.models['openai/gpt-x'].periods[1].rates = flat(4, 20);
  const early = Date.parse('2026-12-31T09:37:00Z');
  for (const confirm of [always, confirmer(official(4, 20), {})]) {
    const { book: next, report } = update(start, { 'openai/gpt-x': offer(flat(4, 20)) }, confirm, early, {}, ['all']);
    assert.deepEqual([next.models, report.held], [start.models, []]);
  }
  // 提早很多天就不是同一件事。
  const sooner = { ...start, generated_at: YESTERDAY };
  assert.equal(update(sooner, { 'openai/gpt-x': offer(flat(4, 20)) }, always, NOW).report.changed.length, 1);
});

test('a new model waits when the official page and the feed disagree', () => {
  const usual = { input: 9, output: 45, cache_read: 0.45 };
  const fast = (input, output, read) => ({ mode: 'fast', input, output, cache_read: read });
  const confirm = confirmer(official(9, 45, 0.45, { rates: [usual, { mode: 'fast', input: 1.8, output: 90 }] }), {});
  const start = book([{ rates: flat(1, 10) }]);
  const feed = { 'openai/gpt-x': offer([usual, fast(18, 90, 0.9)]) };
  const empty = { ...start, models: {} };
  const held = update(empty, feed, confirm, NOW);
  assert.deepEqual([held.book.models, held.report.held.map(({ key }) => key)], [{}, ['openai/gpt-x']]);
  const accepted = update(held.book, feed, confirm, NOW + DAY, held.pending, ['openai/gpt-x']);
  assert.deepEqual(accepted.report.added, ['openai/gpt-x']);
});

test('a second change while waiting does not start on the day of the first', () => {
  const start = book([{ rates: flat(2, 10) }]);
  const first = update(start, { 'openai/gpt-x': offer(flat(3, 12)) }, never, NOW);
  const later = { 'openai/gpt-x': offer(flat(4, 20)) };
  const { book: next } = update(first.book, later, always, NOW + 4 * DAY, first.pending);
  assert.equal(next.models['openai/gpt-x'].periods.at(-1).from, '2026-12-24T12:00:00Z');
});

test('an announced price that starts while a change waits keeps the periods in order', () => {
  const planned = { from: '2026-12-22T08:00:00Z', rates: flat(4, 20), source: 'models.dev' };
  const start = book([{ rates: flat(2, 10) }, planned]);
  const first = update(start, { 'openai/gpt-x': offer(flat(3, 12), [planned]) }, never, NOW);
  const second = update(first.book, { 'openai/gpt-x': offer(flat(3, 12)) }, never, NOW + 3 * DAY, first.pending);
  const { book: next } = update(second.book, { 'openai/gpt-x': offer(flat(3, 12)) }, always, NOW + 4 * DAY, second.pending);
  assert.deepEqual(next.models['openai/gpt-x'].periods.map((period) => period.from), [undefined, planned.from, '2026-12-24T12:00:00Z']);
  validate(next, second.book);
});

test('a price that only changed on the official page is reported', () => {
  const start = book([{ rates: flat(2, 10, 0.1) }]);
  const confirm = confirmer(official(4, 20, 0.2), {});
  for (const feed of [{ 'openai/gpt-x': offer(flat(2, 10, 0.1)) }, {}]) {
    const { book: next, report } = update(start, feed, confirm, NOW);
    assert.deepEqual(next.models, start.models);
    assert.deepEqual(report.held.map((held) => held.to), [flat(4, 20, 0.2)]);
    const { pending } = update(start, feed, confirm, NOW);
    const accepted = update(start, feed, confirm, NOW, pending, ['all']).book;
    assert.deepEqual(accepted.models['openai/gpt-x'].periods.at(-1).rates, flat(4, 20, 0.2));
  }
});

test('every listed price is checked against the official page', () => {
  const usual = { input: 2, output: 10, cache_read: 0.1, cache_write: { '30m': 2.5 } };
  const long = { min_prompt_tokens: 272_001, input: 4, output: 15, cache_read: 0.2, cache_write: { '30m': 5 } };
  const { min_prompt_tokens: _, ...listedLong } = long;
  const confirm = confirmer(official(2, 10, 0.1, { rates: [usual, { min_prompt_tokens: 272_001, ...listedLong }] }), {});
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
  const confirm = confirmer(official(2, 10, 0.1, { rates: [usual, { min_prompt_tokens: 272_001, ...listedLong }, fast] }), {});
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

test('a price the second source does not list waits even when the base price is confirmed', () => {
  const start = book([{ rates: flat(1, 10, 0.1) }]);
  const listed = (read) => confirmer({ openai: new Map([['gpt x', { name: 'gpt-x', input: { now: 1 }, output: { now: 10 }, cached: read && { now: read } }]]) }, {});
  const perToken = { input_cost_per_token: 1e-6, output_cost_per_token: 10e-6 };
  for (const confirm of [listed(null), confirmer({}, { 'gpt-x': perToken })]) {
    const { report } = update(start, { 'openai/gpt-x': offer(flat(1, 10, 0.2)) }, confirm, NOW);
    assert.match(report.held[0].problem, /快取讀取從 0.1 變成 0.2/);
  }
  // 基本價格跟著改變時，相同比例的快取價格可以接受；多出來的價格也要確認。
  const half = confirmer({}, { 'gpt-x': { input_cost_per_token: 0.5e-6, output_cost_per_token: 5e-6 } });
  assert.deepEqual(update(start, { 'openai/gpt-x': offer(flat(0.5, 5, 0.05)) }, half, NOW).report.changed, ['openai/gpt-x']);
  const long = [...flat(1, 10, 0.1), { min_prompt_tokens: 200_001, input: 2, output: 15 }];
  assert.equal(update(start, { 'openai/gpt-x': offer(long) }, listed(0.1), NOW).report.held.length, 1);
});

test('an announced price waits for a person unless the official page says the same', () => {
  const start = book([{ rates: flat(2, 10) }]);
  const feed = { 'openai/gpt-x': offer(flat(2, 10), [{ from: '2027-01-01T08:00:00Z', rates: flat(3.8, 19), source: 'models.dev' }]) };
  // 官方頁面寫的金額或日期不同時，以官方頁面為準。
  for (const [confirm, from, rates] of [
    [never, '2027-01-01T08:00:00Z', flat(3.8, 19)],
    [promised(flat(2, 10), flat(3.5, 19)), '2027-01-01T08:00:00Z', flat(3.5, 19)],
    [promised(flat(2, 10), flat(3.8, 19), 'January 31, 2027'), '2027-02-01T08:00:00Z', flat(3.8, 19)],
  ]) {
    const { report, pending, book: next } = update(start, feed, confirm, NOW);
    assert.deepEqual(report.held.map((held) => held.key), [`openai/gpt-x@${from}`]);
    assert.deepEqual(next.models, start.models);
    const accepted = update(next, feed, confirm, NOW + DAY, pending, ['openai/gpt-x']);
    const added = accepted.book.models['openai/gpt-x'].periods.slice(1);
    assert.deepEqual(added.map((period) => [period.from, period.rates]), [[from, rates]]);
    // 接受過的預告不會每天再問一次。
    assert.deepEqual(update(accepted.book, feed, confirm, NOW + 2 * DAY).report.held, []);
  }
  assert.deepEqual(update(start, feed, promised(flat(2, 10), flat(3.8, 19)), NOW).report.changed, ['openai/gpt-x']);
});

test('an announced price that disappears is kept until a person agrees', () => {
  const start = book([{ rates: flat(2, 10) }, later(20)]);
  const id = 'openai/gpt-x@2027-01-01T08:00:00Z';
  const gone = { 'openai/gpt-x': offer(flat(2, 10)) };
  const first = update(start, gone, always, NOW);
  assert.deepEqual(first.book.models, start.models);
  assert.deepEqual(first.report.held.map(({ key, to }) => [key, to]), [[id, flat(2, 10)]]);
  // 隔天又出現時不用處理；確認取消才拿掉。
  const back = update(first.book, { 'openai/gpt-x': offer(flat(2, 10), [later(20)]) }, always, NOW + DAY, first.pending);
  assert.deepEqual([back.book.models, back.report.held, back.pending], [start.models, [], {}]);
  const cancelled = update(first.book, gone, always, NOW + DAY, first.pending, [id]);
  assert.deepEqual(cancelled.book.models['openai/gpt-x'].periods, [{ rates: flat(2, 10) }]);
  // 官方頁面仍寫著預告時，models.dev 漏掉也不受影響。
  const kept = update(start, gone, promised(flat(2, 10), flat(1, 20)), NOW);
  assert.deepEqual([kept.report.held, kept.book.models], [[], start.models]);
});

test('prices, thresholds and peak hours that only the official page has are reported', () => {
  const usual = { input: 2, output: 10, cache_read: 0.1 };
  const long = { min_prompt_tokens: 272_001, input: 4, output: 15, cache_read: 0.2 };
  const peak = { weekday_hours_utc: [[12, 18]], input: 4, output: 20, cache_read: 0.2 };
  const held = (rates, listed) => {
    const start = book([{ rates }]);
    const { book: next, report } = update(start, { 'openai/gpt-x': offer(rates) }, confirmer(official(2, 10, 0.1, { rates: listed }), {}), NOW);
    assert.deepEqual(next.models, start.models);
    return report.held.map(({ from, to }) => differences(from, to));
  };
  assert.deepEqual(held([usual, long], [usual, long]), []);
  assert.deepEqual(held([usual], [usual, long]), [['長提示：門檻 沒有 → 272001、輸入 沒有 → 4、輸出 沒有 → 15、快取讀取 沒有 → 0.2']]);
  assert.deepEqual(held([usual, long], [usual, { ...long, min_prompt_tokens: 200_001 }]), [['長提示：門檻 272001 → 200001']]);
  assert.deepEqual(held([usual, peak], [usual, { ...peak, weekday_hours_utc: [[10, 20]] }]), [['尖峰：時段 [[12,18]] → [[10,20]]']]);
});

test('a new fast price also changes its cache prices', () => {
  const usual = { input: 8, output: 40, cache_read: 0.2, cache_write: { '5m': 10, '1h': 16 } };
  const fast = { mode: 'fast', input: 16, output: 80, cache_read: 0.4, cache_write: { '5m': 20, '1h': 32 } };
  const confirm = confirmer(official(8, 40, 0.2, { rates: [usual, { mode: 'fast', input: 12, output: 60 }] }), {});
  for (const rates of [[usual, fast], [usual]]) {
    const { report } = update(book([{ rates }]), { 'openai/gpt-x': offer(rates) }, confirm, NOW);
    assert.deepEqual(report.held[0].to, [usual, { mode: 'fast', input: 12, output: 60, cache_read: 0.3, cache_write: { '5m': 15, '1h': 24 } }]);
  }
});

test('the Copilot notes announce prices and take over when the table is late', () => {
  const md = `## Pricing tables

| Model | Release status | Category | Tier | Threshold (input tokens) | Input | Cached input | Cache write | Output |
| --- | --- | --- | --- | --- | --: | --: | --: | --: |
| GPT-X | GA | Powerful | Default | ≤ 272K | $2.00 | $0.10 | $2.50 | $10.00 |
| GPT-X | GA | Powerful | Long context | > 272K | $4.00 | $0.20 | $5.00 | $15.00 |

| Model | Release status | Category | Input | Cached input | Output |
| --- | --- | --- | --: | --: | --: |
| MAI Code 2[^promo] | GA | Powerful | $0.50 | $0.025 | $2.50 |
| Other | GA | Powerful | $1.00 | $0.10 | $5.00 |

[^promo]: MAI Code 2 is available at $0.50 per 1M input tokens until May 17, 2027. Starting May 17, 2027, pricing is $1.00 per 1M input tokens, $0.05 per 1M cached input tokens, and $5.00 per 1M output tokens.
`;
  const [, parse] = OFFICIAL['github-copilot'];
  const entry = (now) => [...parse(md, Date.parse(now)).values()].find(({ name }) => name.startsWith('MAI'));
  const start = [{ input: 0.5, output: 2.5, cache_read: 0.025 }];
  const after = [{ input: 1, output: 5, cache_read: 0.05 }];
  assert.deepEqual([entry('2027-05-17T06:59:00Z').rates, entry('2027-05-17T06:59:00Z').next], [start, { from: '2027-05-17T07:00:00Z', rates: after }]);
  assert.deepEqual([entry('2027-05-17T07:00:00Z').rates, entry('2027-05-17T07:00:00Z').next], [after, undefined]);
  assert.deepEqual([...parse(md, NOW).values()][0].rates.map((rate) => rate.min_prompt_tokens), [undefined, 272_001]);
  for (const [text, from] of [['1M', 1_000_001], ['1.05M', 1_050_001], ['0.4M', 400_001], ['1,050,000', 1_050_001]]) {
    assert.equal([...parse(md.replace('> 272K', `> ${text}`), NOW).values()][0].rates[1].min_prompt_tokens, from);
  }
  for (const text of ['larger', '1', '1.0000001K']) assert.throws(() => parse(md.replace('> 272K', `> ${text}`), NOW), /門檻/);
  // 只有其中一張表改了欄名。
  assert.throws(() => parse(md.replace('| Category | Input |', '| Category | Prompt |'), NOW), /欄位改了/);
});

test('the xAI page lists its own long prompt price for fast mode', () => {
  const md = `### Text API Pricing

| Model | Context | Input / 1M tokens | Cached input / 1M tokens | Output / 1M tokens |
| --- | --- | --- | --- | --- |
| grok-4.7 (< 200k prompt tokens) | 500k | $2.00 | $0.50 | $6.00 |
| grok-4.7 (≥ 200k prompt tokens) | 500k | $4.00 | $1.00 | $12.00 |

## Grok 4.7 Fast pricing (Grok Build only)

| Prompt tokens | Input | Cached input | Output |
|---|---|---|---|
| \\< 200k | $4.00 / 1M | $1.00 / 1M | $12.00 / 1M |
| ≥ 200k | $6.00 / 1M | $1.50 / 1M | $18.00 / 1M |
`;
  assert.deepEqual([...OFFICIAL.xai[1](md).values()][0].rates, [
    { input: 2, output: 6, cache_read: 0.5 }, { min_prompt_tokens: 200_000, input: 4, output: 12, cache_read: 1 },
    { mode: 'fast', input: 4, output: 12, cache_read: 1 }, { mode: 'fast', min_prompt_tokens: 200_000, input: 6, output: 18, cache_read: 1.5 },
  ]);
});

test('old prices and finished promotions on a page are not read as the price', () => {
  const page = '| GLM | ~~\\$0.15~~ \\$0.075 | <del>$0.50</del> $0.25 |\n$0.75 through December 31, 2026.   \n$1.50 starting January 1, 2027.\n';
  assert.equal(asOf(page, NOW), '| GLM |  \\$0.075 |  $0.25 |\n$0.75 through December 31, 2026.   \n$1.50 starting January 1, 2027.\n');
  // 太平洋時間還在 12/31 時仍是促銷價。
  assert.match(asOf(page, Date.parse('2027-01-01T07:59:00Z')), /\$0\.75 through/);
  assert.match(asOf(page, Date.parse('2027-01-01T08:00:00Z')), /\n\$1\.50\n$/);
});

test('a renamed column stops the check', () => {
  const columns = ['Model', 'Input', 'Cached Input', 'Cached Input Storage', 'Output'];
  const table = (names) => `| ${names.join(' | ')} |\n|${' --- |'.repeat(names.length)}\n| GLM |${' $1 |'.repeat(names.length - 1)}\n`;
  const page = (names) => `## Models\n\n${table(columns)}\n${table(names)}\n| Tool | Cost |\n| --- | --- |\n| Search | $1 |\n`;
  requireColumns(page(columns), '## Models', [columns]);
  OFFICIAL.zai[1](page(columns));
  // 第二張表少一欄、多一欄、改名或對調都要停止；不是 Token 價格的表不用管。
  const [model, input, cached, storage, output] = columns;
  for (const names of [[model, input, cached, output], [...columns, 'Batch input'], [model, input, 'Cache reads', storage, output], [model, cached, input, storage, output]]) {
    assert.throws(() => OFFICIAL.zai[1](page(names)), /欄位改了/, names.join());
  }
  assert.throws(() => requireColumns(page(columns), '## Prices', [columns]), /找不到/);
  assert.throws(() => requireColumns('## Models\n\nNothing here.\n', '## Models', [columns]), /沒有價格表/);
});

test('a newer bundled file adds to the published history and never replaces it', () => {
  const published = { ...book([{ rates: flat(1, 10) }, { from: '2026-12-10T00:00:00Z', rates: flat(1, 5) }]), revision: 8 };
  const older = { ...book([{ rates: flat(1, 10) }]), revision: 8 };
  assert.equal(latest(published, older), published);
  assert.throws(() => latest(published, { ...older, revision: 9 }), /改寫了歷史價格/);
  const newer = { ...structuredClone(published), revision: 9, aliases: { x: 'openai/gpt-x' }, generated_at: '2027-01-01T00:00:00Z' };
  assert.deepEqual(latest(published, newer), { ...newer, generated_at: published.generated_at });
});

test('a damaged record of waiting changes does not stop the daily check', () => {
  const file = join(mkdtempSync(join(tmpdir(), 'pending-')), 'pending.json');
  assert.deepEqual(readPending(file, []), {});
  for (const text of ['{', 'null', '[]', '{"openai/gpt-x":{"seen":[]}}']) {
    writeFileSync(file, text);
    const errors = [];
    assert.deepEqual([readPending(file, errors), errors.length], [{}, 1], text);
  }
  const pending = { 'openai/gpt-x': { seen: [YESTERDAY, YESTERDAY], rates: flat(1, 5) } };
  writeFileSync(file, JSON.stringify(pending));
  assert.deepEqual(readPending(file, []), pending);
});

test('a file that every dashboard would reject is not published', () => {
  const start = book([{ rates: flat(1, 10) }, { from: '2026-12-01T00:00:00Z', rates: flat(1, 5) }]);
  const [first, second] = start.models['openai/gpt-x'].periods;
  validate(start, start);
  for (const periods of [[first], [{ rates: flat(2, 10) }, second], [first, second, { ...second, from: '2026-11-01T00:00:00Z' }], [first, { ...second, rates: [{ ...flat(1, 5)[0], mode: 'fast' }] }]]) {
    assert.throws(() => validate(book(periods), start), JSON.stringify(periods));
  }
  // 看板讀不懂的門檻、時段或價格。
  for (const odd of [{ min_prompt_tokens: 2.05 }, { min_prompt_tokens: 2 }, { weekday_hours_utc: [[12.5, 18]] }, { weekday_hours_utc: [[18, 12]] }, { input: 0.00000012 }, { mode: 'turbo' }, { cache_write: { default: -1 } }]) {
    const rates = [...second.rates, { ...flat(1, 5)[0], ...odd }];
    assert.throws(() => validate(book([first, second, { from: '2027-01-01T00:00:00Z', rates }]), start), /讀不懂/, JSON.stringify(odd));
  }
});

test('a second row for long prompts is not mistaken for the base price', () => {
  const md = `## Model pricing

| Model | Base input tokens | 5m cache writes | 1h cache writes | Cache hits and refreshes | Output tokens |
| :---- | :---- | :---- | :---- | :---- | :---- |
| Claude Haiku 5.5 (for prompts up to 100,000 tokens) | $0.10 / MTok | $0.125 / MTok | $0.20 / MTok | $0.01 / MTok | $0.50 / MTok |
| Claude Haiku 5.5 (for prompts over 100,000 tokens) | $0.50 / MTok | $0.625 / MTok | $1 / MTok | $0.05 / MTok | $2.50 / MTok |

## Feature pricing

### Fast mode pricing

| Model | Input | Output |
| --- | --- | --- |
| Claude Opus 5.6 | $8 USD / MTok | $40 USD / MTok |

## Next
`;
  const [{ rates }] = [...OFFICIAL.anthropic[1](md).values()];
  assert.deepEqual(rates.map(({ min_prompt_tokens: from, input, cache_write: write }) => [from, input, write['1h']]), [[undefined, 0.1, 0.2], [100_001, 0.5, 1]]);
});

test('the official pages list long prompts, fast mode and cache writes', () => {
  const md = `Use **Short** for requests with up to 272,000 input tokens, including cached input.

### Standard pricing data

| Model | Short context input | Short context output | Short context cached input | Short context 30m write | Short context 12h write | Long context input | Long context output | Long context cached input | Long context 30m write | Long context 12h write |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| gpt-x (<272K context length) | $2.00 | $10.00 | $0.10 | $2.50 | - | $4.00 | $15.00 | - | - | - |

### Fast pricing data

| Model | Short context input | Short context output | Short context cached input | Short context 30m write | Short context 12h write | Long context input | Long context output | Long context cached input | Long context 30m write | Long context 12h write |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| gpt-x | $4.00 | $20.00 | - | - | - | - | - | - | - | - |

### Batch pricing data
| gpt-x | $1.00 | $5.00 | - | - |
`;
  const expected = [
    { input: 2, output: 10, cache_read: 0.1, cache_write: { '30m': 2.5 } }, { min_prompt_tokens: 272_001, input: 4, output: 15 },
    { mode: 'fast', input: 4, output: 20 },
  ];
  const withNote = (note) => OFFICIAL.openai[1](md.replace(/^.*\n/, `${note}\n`)).get('gpt x').rates;
  for (const note of [
    'Use **Short** for requests with up to 272,000 input tokens.',
    'Use **Long** for requests with **&gt; 272K** input tokens.',
    'Use **Long** for prompts with \\>272K input tokens.',
    'Use Long for requests with more than 272K input tokens. Caching is eligible above 1,024 input tokens.',
    'Use **Long** for requests with `> 272K` input tokens.',
  ]) {
    assert.deepEqual(withNote(note), expected);
  }
  assert.throws(() => withNote('Use Long for requests with\n> 272K input tokens.'), /門檻/);
  assert.throws(() => withNote('Use Short for requests with up to 272,000 input tokens.\nUse Long for requests with >280,000 input tokens.'), /門檻/);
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
  const everything = Object.assign(() => '官方頁面', { lists: () => true });
  assert.deepEqual(update(start, { 'openai/gpt-x': offer(usual) }, everything, NOW).report.changed, ['openai/gpt-x']);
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
  const [{ rates, next }] = prices.values();
  assert.deepEqual([rates, next], [
    [{ input: 0.75, output: 3.75, cache_read: 0.075 }], { from: '2027-01-01T08:00:00Z', rates: [{ input: 1.5, output: 7.5, cache_read: 0.15 }] },
  ]);
  const long = (short, longer) => `$${short}, prompts <= 200k tokens    \n$${longer}, prompts > 200k tokens`;
  const tiered = parseGooglePage([
    '## Gemini 3.1 Pro {#gemini-3.1-pro}', '', 'Standard', '',
    table([row('Input price', long(2, 4)), row('Output price', long(12, 18)), row('Context caching price', `${long('0.20', '0.40')}    \n$4.50 / 1,000,000 tokens per hour (storage price)`)]),
    '', 'Priority', '', table([row('Input price', long(3.6, 7.2)), row('Output price', long(21.6, 32.4))]),
  ].join('\n'));
  assert.deepEqual([...tiered.values()][0].rates, [
    { input: 2, output: 12, cache_read: 0.2 }, { min_prompt_tokens: 200_001, input: 4, output: 18, cache_read: 0.4 },
    { mode: 'fast', input: 3.6, output: 21.6 }, { mode: 'fast', min_prompt_tokens: 200_001, input: 7.2, output: 32.4 },
  ]);
});

test('the Ollama page uses the off-peak row as the base price', () => {
  const row = (name, ...prices) => `<tr>\n<td class="a"><a href="/library/x">${name}</a></td>${prices.map((p) => `<td class="b">${p}</td>`).join('')}</tr>`;
  const html = [
    '<p>Off-peak prices apply outside 12:00&ndash;18:00 UTC on weekdays and all day on weekends.</p>',
    row('clef', '$0.24', '–', '–'),
    row('deepseek-v4.1-flash', '$0.30', '$0.006', '$1.20'),
    row('deepseek-v4.1-flash (Off-Peak)', '$0.15', '$0.003', '$0.60'),
  ].join('');
  const prices = [...parseOllamaPage(html).values()].map(({ name, input, output, cached }) => [name, input.now, output.now, cached.now]);
  assert.deepEqual(prices, [['deepseek-v4.1-flash', 0.15, 0.6, 0.003]]);
  assert.deepEqual([...parseOllamaPage(html).values()][0].rates, [
    { input: 0.15, output: 0.6, cache_read: 0.003 }, { weekday_hours_utc: [[12, 18]], input: 0.3, output: 1.2, cache_read: 0.006 },
  ]);
  assert.throws(() => parseOllamaPage(html.replace('Off-peak prices apply', 'Prices vary')), /尖峰時段/);
});

test('the published file keeps one model per line and round-trips', () => {
  const start = book([{ rates: flat(1, 10) }]);
  const text = serialize({ ...start, aliases: { x: 'openai/gpt-x' } });
  assert.deepEqual(JSON.parse(text), { ...start, aliases: { x: 'openai/gpt-x' } });
  assert.equal(text.split('\n').filter((line) => line.startsWith('"openai/')).length, 1);
});
