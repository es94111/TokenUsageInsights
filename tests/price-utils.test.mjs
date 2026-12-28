import test from 'node:test';
import assert from 'node:assert/strict';
import i18n from '../static/i18n.js';
import { estimatedState, filterPriceRows, formatUnitPrice, officialPriceRows, unpricedState } from '../static/price-utils.js';

const NOW = Date.parse('2026-12-21T00:00:00Z');
const rate = (input, extra) => ({ input, output: input * 5, ...extra });
const book = {
  models: {
    'openai/gpt-x': {
      periods: [
        { rates: [rate(10), rate(20, { mode: 'fast' })], source: '發表公告' },
        { from: '2026-12-20T00:00:00Z', rates: [rate(5)], source: '特價公告' },
        { from: '2027-01-01T00:00:00Z', rates: [rate(10)], source: '特價公告' },
      ],
    },
    'anthropic/claude-opus-5-6': { periods: [{ rates: [rate(4)] }] },
  },
};

test('the price in force is separated from past and announced prices', () => {
  const [row] = officialPriceRows(book, NOW);
  assert.equal(row.platform, 'openai');
  assert.equal(row.model, 'gpt-x');
  assert.equal(row.current.input, 5);
  assert.equal(row.changes, 1);
  assert.equal(row.next.from, '2027-01-01T00:00:00Z');
  assert.deepEqual(row.periods.map((period) => [period.rates[0].input, period.active]), [[10, false], [5, true], [10, false]]);
});

test('models are found without knowing the exact punctuation', () => {
  const rows = officialPriceRows(book, NOW);
  assert.deepEqual(filterPriceRows(rows, 'Opus 5.6').map((row) => row.model), ['claude-opus-5-6']);
  assert.equal(filterPriceRows(rows, ' ').length, 2);
  assert.equal(filterPriceRows(rows, 'gemini').length, 0);
});

test('small unit prices keep all their digits', () => {
  assert.equal(formatUnitPrice(4), '$4.00');
  assert.equal(formatUnitPrice(0.0125), '$0.0125');
  assert.equal(formatUnitPrice(0), '$0.00');
  assert.equal(formatUnitPrice(undefined), '—');
});

test('usage without an official price never looks free', () => {
  assert.equal(unpricedState(0, 0), 'none');
  assert.equal(unpricedState(1.5, 0), 'none');
  assert.equal(unpricedState(1.5, 100), 'some');
  assert.equal(unpricedState(0, 100), 'all');
});

test('estimated costs are marked as a whole or in part', () => {
  assert.equal(estimatedState(1.5, 0), 'none');
  assert.equal(estimatedState(1.5, undefined), 'none');
  assert.equal(estimatedState(1.5, 0.5), 'some');
  assert.equal(estimatedState(0.1 + 0.2, 0.3), 'all');
});

test('every language has the price texts with the same placeholders', () => {
  const holes = (text) => (text.match(/\{\w+\}/g) ?? []).sort();
  const keys = Object.keys(i18n['zh-TW']).filter((key) => /^(pricing_|unpriced|estimated_|cost_note)/.test(key));
  assert.ok(keys.length > 25);
  for (const [language, texts] of Object.entries(i18n)) {
    for (const key of keys) assert.deepEqual(holes(texts[key] ?? 'missing {x}'), holes(i18n['zh-TW'][key]), `${language} ${key}`);
  }
});
