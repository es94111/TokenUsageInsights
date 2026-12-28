#!/usr/bin/env node
// 每日核對官方價格並更新 prices/v1.json。所有電腦都只讀這個檔案。
//
// 規則：已經生效的價格不可修改，只能往後新增時段，所以新價格不會改到更早的用量。
// models.dev 提供完整價格，但必須與官方頁面或 LiteLLM 一致才採用；其餘變更列為待確認。
// 官方頁面列出的每一個價格都以官方頁面為準，models.dev 還沒更新時也會發現。
// 兩次核對之間才開始的預告價格，要等核對時確實生效才算歷史；延後或取消時會拿掉。
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { officialKey, parseGeminiProvider, parsePrice, parseTableProvider, stripMarkup } from './pricing-check.mjs';

const LITELLM_URL = 'https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json';
const feedUrl = (platform) => `https://models.dev/experimental/v2.0/providers/${platform}.json`;

// 平台名稱與 LiteLLM 的鍵。
const PLATFORMS = {
  anthropic: (id) => [id],
  openai: (id) => [id],
  google: (id) => [`gemini/${id}`],
  xai: (id) => [`xai/${id}`],
  'github-copilot': (id) => [`github_copilot/${id}`],
  moonshotai: (id) => [`moonshot/${id}`],
  zai: (id) => [`zai/${id}`],
  minimax: (id) => [`minimax/${id}`],
  deepseek: (id) => [`deepseek/${id}`],
  meta: (id) => [`meta/${id}`],
  xiaomi: (id) => [`xiaomi_mimo/${id}`, `xiaomi/${id}`],
  alibaba: (id) => [`dashscope/${id}`],
  mistral: (id) => [`mistral/${id}`],
  'ollama-cloud': (id) => [`ollama/${id}:cloud`, `ollama/${id}`],
};

// Google 的頁面改用 HTML 表格，第一個 `Standard` 表格的最後一欄是付費價格。
export function parseGooglePage(md) {
  const entries = new Map();
  for (const section of md.split(/^## /m).slice(1)) {
    const id = section.split('\n', 1)[0].match(/\{#([^}]+)\}/)?.[1];
    const name = section.split('\n', 1)[0].replace(/\{#.*$/, '').replace(/[^\x20-\x7E]/g, '').trim();
    const table = section.match(/^Standard\s*<table>([\s\S]*?)<\/table>/m)?.[1] ?? '';
    const row = {};
    for (const [, cells] of table.matchAll(/<tr>([\s\S]*?)<\/tr>/g)) {
      const [label, ...values] = [...cells.matchAll(/<t[hd][^>]*>([\s\S]*?)<\/t[hd]>/g)].map((cell) => cell[1].replace(/\s+/g, ' ').trim());
      const field = [['Input price', 'input'], ['Output price', 'output'], ['Context caching price', 'cached']]
        .find(([title]) => label.startsWith(title))?.[1];
      // 圖片與影片的輸出另外計價，不是每百萬 token 的價格。
      if (field) row[field] = /per (image|second|minute)|images?\b/i.test(values.at(-1)) ? null : parsePrice(values.at(-1));
    }
    if (row.input && row.output) entries.set(officialKey(name), { name, ...(id && { id }), ...row });
  }
  return entries.size ? entries : parseGeminiProvider(md);
}

// Ollama 的頁面分開列出尖峰與離峰，離峰價才是基本價。
export function parseOllamaPage(html) {
  const entries = new Map();
  for (const [, cells] of html.matchAll(/<tr>([\s\S]*?)<\/tr>/g)) {
    const [label, ...prices] = [...cells.matchAll(/<td[^>]*>([\s\S]*?)<\/td>/g)].map((cell) => stripMarkup(cell[1]).trim());
    const [input, cached, output] = prices.map(parsePrice);
    if (!input || !output) continue;
    const name = label.replace(/\s*\(Off-Peak\)$/i, '');
    if (name !== label || !entries.has(name)) entries.set(name, { name, input, output, cached });
  }
  return entries;
}

// 有些頁面的表格分隔線只有一個 `-`，解析器需要至少兩個。
const parsePlainTable = (heading) => (md) => parseTableProvider(
  md.replace(/^\|(?:\s*:?-+:?\s*\|)+\s*$/gm, (line) => line.replace(/:?-+:?/g, '---')).replace(/\*\*/g, ''),
  heading,
);

// `Threshold (input tokens)` 不是價格欄，註腳編號也不是名稱的一部分。
export const parseCopilotPage = (md) => parsePlainTable('## Pricing tables')(
  md.replaceAll('(input tokens)', '').replace(/\[\^[^\]]+\]/g, ''),
);

// 標題之後的所有表格，每一列是「欄名 → 內容」。
function tableRows(md, heading) {
  const rows = [];
  const level = heading.match(/^#+/)[0].length;
  let headers = null;
  for (const line of md.slice(md.indexOf(heading) + heading.length).split('\n')) {
    if ((line.match(/^#+(?= )/)?.[0].length ?? 9) <= level) break;
    if (!line.startsWith('|')) { headers = null; continue; }
    const cells = line.split('|').slice(1, -1).map((text) => stripMarkup(text).trim());
    if (!headers) headers = cells;
    else if (cells[0] && !/^:?-+:?$/.test(cells[0])) rows.push(Object.fromEntries(cells.map((text, ix) => [headers[ix], text])));
  }
  return rows;
}

// 欄名改了就讀不到那一欄，卻不會有任何錯誤，所以少了必要的欄位時整次核對要失敗。
export function requireColumns(md, heading, names) {
  const start = md.split('\n').findIndex((line) => line.trim() === heading);
  if (start < 0) throw new Error(`找不到「${heading}」`);
  const headers = new Set(tableRows(md, heading).flatMap(Object.keys));
  const missing = names.filter((name) => ![...headers].some((header) => header.replaceAll('*', '').startsWith(name)));
  if (missing.length) throw new Error(`「${heading}」少了欄位：${missing.join('、')}`);
}

// 頁面在這個時間的內容：拿掉畫了刪除線的原價，並把已經到期的促銷換成之後的價格。
export function asOf(page, now) {
  const promotion = /\$[\d.]+\s+through\s+(\w+ \d{1,2}, \d{4})\.\s*(\\?\$[\d.]+)\s+starting[^|<\n]*/gi;
  return page
    .replace(/~~[^~\n]*~~|<(del|s|strike)\b[^>]*>[\s\S]*?<\/\1>/gi, '')
    .replace(promotion, (whole, until, after) => (pacificDate(now) > lastDay(until) ? after : whole));
}

// `December 31, 2026` → `2026-12-31`。
const lastDay = (text) => new Date(`${text} UTC`).toISOString().slice(0, 10);
const listedPrice = (text) => parsePrice(text)?.now;
// 去掉沒有列出的欄位。
const compact = (rate) => Object.fromEntries(Object.entries(rate).filter(([, value]) => value !== undefined
  && (typeof value !== 'object' || Object.keys(value).length)));

function openaiRates(md) {
  return [['### Standard pricing data'], ['### Fast pricing data', 'fast']].flatMap(([heading, mode]) =>
    tableRows(md, heading).flatMap((row) => [['Short context'], ['Long context', true]].map(([band, long]) => {
      const price = (name) => listedPrice(row[`${band} ${name}`]);
      const write = compact({ '30m': price('30m write'), '12h': price('12h write') });
      return [row.Model, compact({ mode, long, input: price('input'), output: price('output'), cache_read: price('cached input'), cache_write: write })];
    })));
}

function anthropicRates(md) {
  const usual = tableRows(md, '## Model pricing').map((row) => [row.Model, compact({
    long: /prompts over/i.test(row.Model) || undefined,
    input: listedPrice(row['Base input tokens']), output: listedPrice(row['Output tokens']),
    cache_read: listedPrice(row['Cache hits and refreshes']),
    cache_write: compact({ '5m': listedPrice(row['5m cache writes']), '1h': listedPrice(row['1h cache writes']) }),
  })]);
  const fast = tableRows(md, '### Fast mode pricing')
    .map((row) => [row.Model, compact({ mode: 'fast', input: listedPrice(row.Input), output: listedPrice(row.Output) })]);
  return [...usual, ...fast];
}

function copilotRates(md) {
  return tableRows(md, '## Pricing tables').map((row) => [row.Model, compact({
    long: row.Tier === 'Long context' || undefined, input: listedPrice(row.Input), output: listedPrice(row.Output),
    cache_read: listedPrice(row['Cached input']), cache_write: compact({ default: listedPrice(row['Cache write']) }),
  })]);
}

// 把頁面上所有的價格附到各個模型，基本價以外的也要核對。
export function attachRates(entries, rates) {
  for (const [name, rate] of rates) {
    const entry = entries.get(officialKey(name ?? ''));
    if (entry && rate.input !== undefined) (entry.rates ??= []).push(rate);
  }
  return entries;
}

const ANTHROPIC_PAGE = 'https://platform.claude.com/docs/en/about-claude/pricing.md';
const bands = (...names) => ['Short context', 'Long context'].flatMap((band) => names.map((name) => `${band} ${name}`));
const checked = (tables, parse) => (md) => {
  for (const [heading, ...names] of tables) requireColumns(md, heading, names);
  return parse(md);
};
const labelled = (labels, parse) => (page) => {
  const missing = labels.filter((label) => !page.includes(label));
  if (missing.length) throw new Error(`頁面少了：${missing.join('、')}`);
  return parse(page);
};

export const OFFICIAL = {
  anthropic: [ANTHROPIC_PAGE, checked([
    ['## Model pricing', 'Base input tokens', '5m cache writes', '1h cache writes', 'Cache hits and refreshes', 'Output tokens'],
    ['### Fast mode pricing', 'Input', 'Output'],
  ], (md) => attachRates(parseTableProvider(md, '## Model pricing'), anthropicRates(md)))],
  openai: ['https://developers.openai.com/api/docs/pricing.md', checked(
    ['### Standard pricing data', '### Fast pricing data'].map((heading) => [heading, ...bands('input', 'output', 'cached input', '30m write', '12h write')]),
    (md) => attachRates(parseTableProvider(md, '### Standard pricing data'), openaiRates(md)),
  )],
  google: ['https://aistudio.google.com/docs/pricing.md', labelled(['Input price', 'Output price', 'Context caching price'], parseGooglePage)],
  minimax: ['https://platform.minimax.io/docs/guides/pricing-paygo.md', checked([['### Official Models', 'Input', 'Output', 'Prompt caching Read']], parsePlainTable('### Official Models'))],
  'ollama-cloud': ['https://ollama.com/pricing', labelled(['Cached input'], parseOllamaPage)],
  zai: ['https://docs.z.ai/guides/overview/pricing.md', checked([['## Models', 'Input', 'Cached Input', 'Output']], parsePlainTable('## Models'))],
  xai: ['https://docs.x.ai/developers/models.md', checked([['### Text API Pricing', 'Input', 'Cached input', 'Output']], (md) => parseTableProvider(md, '### Text API Pricing'))],
  'github-copilot': ['https://docs.github.com/en/copilot/reference/copilot-billing/models-and-pricing.md', checked([['## Pricing tables', 'Tier', 'Input', 'Cached input', 'Cache write', 'Output']], (md) => attachRates(parseCopilotPage(md), copilotRates(md)))],
};

const OPERATORS = {
  equals: (a, b) => a === b,
  gt: (a, b) => a > b,
  gte: (a, b) => a >= b,
  lt: (a, b) => a < b,
  lte: (a, b) => a <= b,
  in: (a, b) => b.includes(a),
};

function matches(when, context, unknown) {
  return Object.entries(when).every(([key, condition]) => {
    if (key === 'all') return condition.every((part) => matches(part, context, unknown));
    if (key === 'any') return condition.some((part) => matches(part, context, unknown));
    if (key === 'not') return !matches(condition, context, unknown);
    if (key === 'holiday') unknown.add('holiday');
    if (!(key in context)) {
      unknown.add(key);
      return false;
    }
    return Object.entries(condition).every(([operator, wanted]) => {
      if (OPERATORS[operator]) return OPERATORS[operator](context[key], wanted);
      unknown.add(`${key}.${operator}`);
      return false;
    });
  });
}

function mergeInto(target, source) {
  for (const [key, value] of Object.entries(source)) {
    if (key === 'when') continue;
    const nested = value && typeof value === 'object' && target[key] && typeof target[key] === 'object';
    if (nested) mergeInto(target[key], value);
    else target[key] = structuredClone(value);
  }
  return target;
}

// 倍率可以是一個數字，也可以只指定其中幾項。
function factorFor(factor, path) {
  let current = factor;
  for (const key of path) {
    if (typeof current === 'number') return current;
    current = current?.[key];
  }
  return typeof current === 'number' ? current : 1;
}

function ratesAt(cost, context, unknown) {
  const side = (name) => {
    const { overrides = [], ...base } = structuredClone(cost.text[name] ?? {});
    for (const override of overrides) if (matches(override.when, context, unknown)) mergeInto(base, override);
    return base;
  };
  const input = side('input');
  const output = side('output');
  if (typeof input.price !== 'number' || typeof output.price !== 'number') return null;
  if (input.unit && input.unit !== 'token') return null;
  const factors = (cost.multipliers ?? [])
    .filter((m) => typeof m.factor === 'number' || m.factor?.text !== undefined)
    .filter((m) => matches(m.when, context, unknown))
    .map((m) => m.factor);
  const price = (value, ...path) => {
    const exact = factors.reduce((total, factor) => total * factorFor(factor, ['text', ...path]), value);
    const rounded = Math.round(exact * 1e6) / 1e6;
    if (!(rounded >= 0 && rounded <= 10_000) || Math.abs(exact - rounded) > 1e-9) throw new Error(`價格無法表示: ${exact}`);
    return rounded;
  };
  const rates = { input: price(input.price, 'input', 'price'), output: price(output.price, 'output', 'price') };
  const { read, write } = input.cache ?? {};
  if (typeof read === 'number') rates.cache_read = price(read, 'input', 'cache', 'read');
  const writes = typeof write === 'number' ? { default: write } : write;
  if (writes) {
    rates.cache_write = Object.fromEntries(
      Object.entries(writes).map(([kept, value]) => [kept, price(value, 'input', 'cache', 'write')]),
    );
  }
  return rates;
}

function collect(value, key, found = []) {
  if (value && typeof value === 'object') {
    for (const [name, child] of Object.entries(value)) {
      if (name === key) found.push(child);
      collect(child, key, found);
    }
  }
  return found;
}

// 某一天的所有價格列：模式 × 提示長度 × 平日尖峰時段。
function ratesOn(cost, date, unknown) {
  const text = JSON.stringify(cost);
  const fastTier = text.includes('"fast"') ? 'fast' : text.includes('"priority"') ? 'priority' : null;
  const bands = new Set([0]);
  for (const condition of collect(cost, 'context')) {
    for (const [operator, tokens] of Object.entries(condition)) {
      bands.add(['gt', 'lte'].includes(operator) ? tokens + 1 : tokens);
    }
  }
  const rows = [];
  for (const [mode, tier] of [['standard', 'default'], ['fast', fastTier]]) {
    if (!tier) continue;
    let previous = null;
    for (const band of [...bands].sort((a, b) => a - b)) {
      const at = (day, hour) => ratesAt(cost, {
        context: band, date, service_tier: tier, batch: false, region: 'global', holiday: '',
        utc_days: day, utc_hours: `${String(hour).padStart(2, '0')}:00`,
      }, unknown);
      const usual = at('sun', 0);
      if (!usual) return null;
      const peaks = new Map();
      for (let hour = 0; hour < 24; hour += 1) {
        if (!isDeepStrictEqual(at('sun', hour), usual)) unknown.add('weekend hours');
        const rates = at('mon', hour);
        if (isDeepStrictEqual(rates, usual)) continue;
        const id = JSON.stringify(rates);
        const windows = peaks.get(id) ?? [];
        if (windows.at(-1)?.[1] === hour) windows.at(-1)[1] = hour + 1;
        else windows.push([hour, hour + 1]);
        peaks.set(id, windows);
      }
      const group = [usual, ...[...peaks].map(([id, windows]) => ({ weekday_hours_utc: windows, ...JSON.parse(id) }))];
      if (isDeepStrictEqual(group, previous)) continue;
      previous = group;
      for (const rates of group) {
        rows.push({ ...(mode === 'fast' && { mode }), ...(band && { min_prompt_tokens: band }), ...rates });
      }
    }
  }
  return rows;
}

const iso = (time) => new Date(time).toISOString().replace('.000Z', 'Z');
export const pacificDate = (time) => new Intl.DateTimeFormat('en-CA', { timeZone: 'America/Los_Angeles' }).format(time);

// 公告只寫日期時，供應商指的是太平洋時間當天零點。
export function pacificMidnight(date) {
  const midnight = Date.parse(`${date}T00:00:00Z`);
  const offset = [7, 8].find((hours) => {
    const time = midnight + hours * 3_600_000;
    return pacificDate(time) === date && pacificDate(time - 1) !== date;
  });
  return midnight + offset * 3_600_000;
}

// 把 models.dev 的條件式價格展開成現在與已公告的未來價格。
export function expand(cost, now) {
  if (!cost?.text) return null;
  const today = pacificDate(now);
  const unknown = new Set();
  const current = ratesOn(cost, today, unknown);
  if (!current) return null;
  const dates = collect(cost, 'date').flatMap((condition) => Object.values(condition));
  const future = [];
  for (const date of [...new Set(dates)].filter((value) => value > today).sort()) {
    const rates = ratesOn(cost, date, unknown);
    if (isDeepStrictEqual(rates, future.at(-1)?.rates ?? current)) continue;
    const from = pacificMidnight(date);
    future.push({ from: iso(from), uncertain: [`${date}T00:00:00Z`, iso(from)], rates, source: 'models.dev' });
  }
  return { current, future, notModeled: [...unknown].sort() };
}

function baseRate(rates) {
  return rates.find((rate) => !rate.mode && !rate.min_prompt_tokens && !rate.weekday_hours_utc);
}

const FIELDS = ['input', 'output', 'cache_read', 'cache_write.default', 'cache_write.5m', 'cache_write.1h', 'cache_write.30m', 'cache_write.12h'];
const valueOf = (rate, field) => field.split('.').reduce((value, key) => value?.[key], rate);
const sameBand = (a, b) => ['mode', 'min_prompt_tokens'].every((key) => a[key] === b[key]) && isDeepStrictEqual(a.weekday_hours_utc, b.weekday_hours_utc);

const order = (rate) => (rate.mode ? 1e12 : 0) + (rate.min_prompt_tokens ?? 0) * 2 + (rate.weekday_hours_utc ? 1 : 0);
const ordered = (rates) => [...rates].sort((a, b) => order(a) - order(b));
const bandName = (rate) => [rate.mode, (rate.long || rate.min_prompt_tokens) && '長提示', rate.weekday_hours_utc && '尖峰'].filter(Boolean).join('、') || '基本價格';

// 比例、差距與消失的價格。第二個來源沒有列出的部分只能靠這些檢查。
function suspicious(before, after) {
  const base = baseRate(after);
  if (!base.input || !base.output) return '價格為 0';
  for (const old of before ?? []) {
    const rate = after.find((other) => sameBand(old, other));
    if (!rate) return `少了${bandName(old)}`;
    const gone = FIELDS.find((field) => valueOf(old, field) !== undefined && valueOf(rate, field) === undefined);
    if (gone) return `${bandName(old)}：少了 ${gone}`;
  }
  for (const rate of after) {
    const name = bandName(rate);
    if (rate.cache_read > rate.input) return `${name}：快取讀取比一般輸入貴`;
    for (const field of FIELDS) {
      const value = valueOf(rate, field);
      if (value === undefined) continue;
      if (field.startsWith('cache_write') && value > rate.input * 3) return `${name}：${field} 超過輸入的 3 倍`;
      const usual = valueOf(base, field);
      if (usual && (value > usual * 10 || value * 10 < usual)) return `${name}：${field} 是 ${value}，基本價格是 ${usual}`;
      const old = before && valueOf(before.find((other) => sameBand(other, rate)) ?? {}, field);
      if (old && (value >= old * 10 || value * 10 <= old)) return `${name}：${field} 從 ${old} 變成 ${value}`;
    }
  }
  return null;
}

const listedRates = (entry) => entry.rates ?? [{ input: entry.input?.now, output: entry.output?.now, cache_read: entry.cached?.now }];
const isListed = (listed, rate) => !rate.weekday_hours_utc && listed.mode === rate.mode
  && Boolean(listed.long) === Boolean(rate.min_prompt_tokens);

// 官方有列快速模式與長提示，卻沒有兩者合用的價格時，不收錄用倍率推算的那一列。
// 已經發布的歷史不可以改寫，舊的由看板略過。
function announced(rates, entry, current = []) {
  const lists = (mode, long) => entry?.rates?.some((rate) => rate.mode === mode && Boolean(rate.long) === long);
  const isFastLong = (rate) => rate.mode === 'fast' && rate.min_prompt_tokens > 0;
  if (!lists('fast', false) || !lists(undefined, true) || lists('fast', true) || current.some(isFastLong)) return rates;
  return rates.filter((rate) => !isFastLong(rate));
}

// 官方頁面列出的價格優先。models.dev 漏掉整列時，沿用目前的那一列再套上官方價格。
function preferOfficial(rates, entry, current = []) {
  const next = structuredClone(rates);
  for (const listed of listedRates(entry)) {
    let rate = next.find((other) => isListed(listed, other));
    if (!rate) {
      rate = structuredClone(current.find((other) => isListed(listed, other)));
      if (!rate) continue;
      next.push(rate);
    }
    for (const field of FIELDS) {
      const price = valueOf(listed, field);
      if (price === undefined || price === null) continue;
      const [group, kept] = field.split('.');
      if (kept) (rate[group] ??= {})[kept] = price;
      else rate[group] = price;
    }
  }
  return ordered(next);
}

// 第二個來源沒有列出的價格，改變的比例必須和基本價格相同；多出來的價格也要確認。
function unverified(before, after, lists) {
  const [oldBase, base] = [baseRate(before), baseRate(after)];
  for (const rate of after) {
    const old = before.find((other) => sameBand(other, rate));
    for (const field of FIELDS) {
      const [value, previous] = [valueOf(rate, field), old && valueOf(old, field)];
      if (value === undefined || value === previous || lists(rate, field)) continue;
      const main = field === 'output' ? 'output' : 'input';
      const usual = base[main] / oldBase[main];
      if (previous && Math.abs(value / previous - usual) <= 1e-6) continue;
      return `${bandName(rate)}：${field} 從 ${previous ?? '沒有列出'} 變成 ${value}，沒有第二個來源確認`;
    }
  }
  return null;
}

// 預告價格必須和官方頁面寫的金額與日期都相同，否則要由人確認。
function planned(previous, period, entry) {
  const base = baseRate(period.rates);
  const listed = { input: entry?.input?.after, output: entry?.output?.after, cache_read: entry?.cached?.after };
  const until = entry?.input?.until;
  const starts = until && iso(pacificMidnight(new Date(Date.parse(lastDay(until)) + 86_400_000).toISOString().slice(0, 10)));
  const same = Object.entries(listed).every(([field, price]) => (price ?? base[field]) === base[field]);
  if (!listed.input || !listed.output || !same || starts !== period.from) return '官方頁面沒有這個預告';
  return unverified(previous, period.rates, (rate, field) => rate === base && listed[field] !== undefined);
}

// `confirm(key, rates)` 回傳第二個來源的名稱，沒有就回傳 null；`confirm.entry(key)` 是官方頁面
// 上的那個模型；`confirm.lists(key, rate, field)` 是第二個來源有沒有列出這個價格。
// `pending` 記住還沒確認的價格與第一次看到的時間，和價格檔分開存放。`accept` 是使用者看過通知後
// 接受的模型，價格必須和通知裡的相同；`all` 代表全部。
export function update(book, feed, confirm, now, pending = {}, accept = []) {
  const next = structuredClone(book);
  const report = { changed: [], added: [], held: [], unconfirmed: [] };
  const waiting = {};
  const startsBy = (time) => (period) => !period.from || Date.parse(period.from) <= time;
  // 上次核對時就已經生效的才是歷史。
  const isSettled = startsBy(Date.parse(book.generated_at));
  const isStarted = startsBy(now);
  // `id` 是模型，預告價格再加上生效時間。
  const isAccepted = (id, rates) => ['all', id, id.split('@')[0]].some((name) => accept.includes(name))
    && isDeepStrictEqual(pending[id]?.rates, rates);
  const offers = { ...feed };
  // models.dev 移除的模型保留原價，但仍要和官方頁面核對。
  for (const [key, { periods, not_modeled: notModeled = [] }] of Object.entries(book.models)) {
    if (offers[key] || !confirm.entry?.(key)) continue;
    offers[key] = { current: periods.filter(isStarted).at(-1).rates, future: periods.filter((period) => !isStarted(period)), notModeled };
  }
  for (const [key, offer] of Object.entries(offers)) {
    const known = next.models[key];
    let started = known?.periods.filter(isStarted) ?? [];
    const current = started.at(-1);
    const entry = confirm.entry?.(key);
    const lists = (rate, field) => confirm.lists?.(key, rate, field)
      ?? (rate === baseRate([rate]) && !field.startsWith('cache_write'));
    const offered = announced(ordered(offer.current), entry, current?.rates);
    const rates = entry ? preferOfficial(offered, entry, current?.rates) : offered;
    if (!current || !isDeepStrictEqual(ordered(current.rates), rates)) {
      // 上次核對之後才到期的預告沒有成真，改看它之前的價格。
      started = started.filter(isSettled);
      const settled = started.at(-1);
      if (!settled || !isDeepStrictEqual(ordered(settled.rates), rates)) {
        // 等待確認的期間，記住新價格是什麼時候出現的。途中又改成別的價格就重新計算。
        const before = pending[key];
        const seen = before && isDeepStrictEqual(before.rates, rates) ? before.seen : [book.generated_at, iso(now)];
        const second = confirm(key, rates);
        const problem = suspicious(current?.rates, rates)
          ?? (isDeepStrictEqual(rates, offered) ? null : 'models.dev 與官方頁面不同，以官方頁面為準')
          ?? (second ? null : '沒有第二個來源確認')
          ?? (current ? unverified(current.rates, rates, lists) : null);
        if (problem && !(known && isAccepted(key, rates))) {
          if (known) waiting[key] = { seen, rates };
          if (known) report.held.push({ key, problem, from: current.rates, to: rates });
          else report.unconfirmed.push(key);
          continue;
        }
        const source = problem ? 'models.dev 與官方頁面，經人工確認' : `models.dev 與 ${second}`;
        // 只知道是在兩次檢查之間改的，這段期間的費用會標示為推估。晚幾天才確認時，從第一次
        // 看到的時間開始生效；這段期間已經有預告價格生效時，只能從現在開始，歷史不可以改。
        // 新模型不知道更早有沒有改過價，之前的用量也標示為推估。
        const overtaken = settled?.from && Date.parse(settled.from) >= Date.parse(seen[1]);
        const span = overtaken ? [settled.from, iso(now)] : seen;
        started.push(known
          ? { from: span[1], uncertain: span, rates, source }
          : { uncertain: ['2020-01-01T00:00:00Z', iso(now)], rates, source });
      }
    }
    const future = [];
    for (const period of offer.future) {
      // 已經發布、內容沒有改的預告不用再確認一次。
      const published = known?.periods.find((old) => old.from === period.from && isDeepStrictEqual(old.rates, period.rates));
      if (published) {
        future.push(published);
        continue;
      }
      const previous = (future.at(-1) ?? started.at(-1)).rates;
      const problem = suspicious(previous, period.rates) ?? planned(previous, period, entry);
      const id = `${key}@${period.from}`;
      if (problem && !isAccepted(id, period.rates)) {
        waiting[id] = { seen: pending[id]?.seen ?? [book.generated_at, iso(now)], rates: period.rates };
        report.held.push({ key: id, problem: `${period.from} 起，${problem}`, from: started.at(-1).rates, to: period.rates });
        break;
      }
      future.push({ ...period, source: problem ? 'models.dev，經人工確認' : 'models.dev 與官方頁面' });
    }
    const periods = [...started, ...future];
    const changed = { periods, ...(offer.notModeled.length && { not_modeled: offer.notModeled }) };
    if (isDeepStrictEqual(known, changed)) continue;
    next.models[key] = changed;
    (known ? report.changed : report.added).push(key);
  }
  if (report.changed.length || report.added.length) next.revision += 1;
  next.generated_at = iso(now);
  delete next.pending;
  next.models = Object.fromEntries(Object.entries(next.models).sort(([a], [b]) => (a < b ? -1 : 1)));
  return { book: next, report, pending: waiting };
}

// 和看板的檢查相同。不合格的檔案會被每一台電腦整份拒絕，所以發布前先擋下來。
export function validate(book, previous) {
  // 上次核對之後才到期的預告可能延後，不算歷史。
  const isSettled = (period) => !period.from || Date.parse(period.from) <= Date.parse(previous.generated_at);
  const content = ({ from, rates }) => ({ from, rates });
  for (const [key, { periods }] of Object.entries(book.models)) {
    if (!periods.length || periods.slice(1).some((period, ix) => !period.from || (periods[ix].from && Date.parse(periods[ix].from) >= Date.parse(period.from)))) {
      throw new Error(`${key}: 時段沒有依時間排列`);
    }
    if (!periods.every((period) => baseRate(period.rates))) throw new Error(`${key}: 缺少基本價格`);
  }
  for (const [key, { periods }] of Object.entries(previous.models)) {
    const history = periods.filter(isSettled).map(content);
    const kept = (book.models[key]?.periods ?? []).slice(0, history.length).map(content);
    if (!isDeepStrictEqual(kept, history)) throw new Error(`${key}: 改寫了歷史價格`);
  }
  for (const [alias, key] of Object.entries(book.aliases)) if (!book.models[key]) throw new Error(`別名 ${alias} 指向不存在的 ${key}`);
}

const plainName = (name) => name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
const agrees = (rate, [input, output, cached]) => {
  const close = (a, b) => a === undefined || b === undefined || Math.abs(a - b) < 1e-9;
  return input !== undefined && Math.abs(rate.input - input) < 1e-9 && close(rate.output, output) && close(rate.cache_read, cached);
};

export function confirmer(official, litellm) {
  const entry = (key) => {
    const [platform, ...rest] = key.split('/');
    const id = rest.join('/');
    const named = (name) => [...(official[platform]?.values() ?? [])]
      .find((listed) => [listed.name, listed.id].some((text) => text && plainName(text) === plainName(name)));
    // Ollama 的頁面不列出版本標籤，例如 `deepseek-v4.1-flash:1017`。
    return named(id) ?? (platform === 'ollama-cloud' ? named(id.split(':')[0]) : undefined);
  };
  const second = (key) => {
    const [platform, ...rest] = key.split('/');
    const usd = (value) => (value === undefined || value === null ? undefined : value * 1e6);
    const known = (PLATFORMS[platform]?.(rest.join('/')) ?? []).map((name) => litellm[name]).find(Boolean);
    return known && [known.input_cost_per_token, known.output_cost_per_token, known.cache_read_input_token_cost].map(usd);
  };
  const confirm = (key, rates) => {
    const rate = baseRate(rates);
    const listed = entry(key);
    // 官方頁面列出不同價格時，不可以改用其他來源蓋過去。
    if (listed) return agrees(rate, [listed.input?.now, listed.output?.now, listed.cached?.now]) ? '官方頁面' : null;
    const other = second(key);
    return other && agrees(rate, other) ? 'LiteLLM' : null;
  };
  const lists = (key, rate, field) => {
    const listed = entry(key);
    if (listed) return listedRates(listed).some((other) => isListed(other, rate) && (valueOf(other, field) ?? null) !== null);
    const other = second(key);
    return rate === baseRate([rate]) && other?.[['input', 'output', 'cache_read'].indexOf(field)] !== undefined;
  };
  return Object.assign(confirm, { entry, lists });
}

// models.dev 有時漏列 Fast Mode。官方頁面只列輸入與輸出，快取價格依相同倍率計算。
export function addFastMode(feed, anthropicPage) {
  for (const { name, input, output } of parseTableProvider(anthropicPage, '### Fast mode pricing').values()) {
    const rates = feed[`anthropic/${plainName(name)}`]?.current;
    if (!rates || rates.some((rate) => rate.mode === 'fast')) continue;
    const base = baseRate(rates);
    const factor = input.now / base.input;
    if (Math.abs(base.output * factor - output.now) > 1e-9) continue;
    const scale = (price) => Math.round(price * factor * 1e6) / 1e6;
    rates.push({
      mode: 'fast', input: input.now, output: output.now,
      ...(base.cache_read !== undefined && { cache_read: scale(base.cache_read) }),
      ...(base.cache_write && {
        cache_write: Object.fromEntries(Object.entries(base.cache_write).map(([kept, price]) => [kept, scale(price)])),
      }),
    });
  }
}

async function download(url) {
  const response = await fetch(url, { signal: AbortSignal.timeout(60_000) });
  if (!response.ok) throw new Error(`HTTP ${response.status}: ${url}`);
  return response.text();
}

export async function loadSources(now, errors = []) {
  const feed = {};
  for (const platform of Object.keys(PLATFORMS)) {
    const { models } = JSON.parse(await download(feedUrl(platform)));
    for (const [id, model] of Object.entries(models)) {
      try {
        const offer = expand(model.cost, now);
        if (offer) feed[`${platform}/${id}`] = offer;
      } catch (error) {
        errors.push(`${platform}/${id}: ${error.message}`);
      }
    }
  }
  const official = {};
  for (const [platform, [url, parse]] of Object.entries(OFFICIAL)) {
    const page = asOf(await download(url), now);
    try {
      official[platform] = parse(page);
    } catch (error) {
      throw new Error(`${platform} 的官方頁面改版了，${error.message}: ${url}`);
    }
    if (url === ANTHROPIC_PAGE) addFastMode(feed, page);
    // 頁面改版後解析不到價格時必須失敗，不能默默改用其他來源。
    if (official[platform].size < 3) throw new Error(`解析不到 ${platform} 的官方價格: ${url}`);
  }
  return { feed, official, litellm: JSON.parse(await download(LITELLM_URL)) };
}

// 每個模型一行，讓 Git 差異看得出哪個模型新增了時段。
export function serialize({ models, aliases, ...head }) {
  const lines = (entries) => Object.entries(entries).map(([key, value]) => `${JSON.stringify(key)}: ${JSON.stringify(value)}`).join(',\n');
  return `${JSON.stringify(head).slice(0, -1)},\n"aliases": {\n${lines(aliases)}\n},\n"models": {\n${lines(models)}\n}}\n`;
}

function describe({ changed, added, held, unconfirmed }, errors) {
  const list = (title, items) => (items.length ? [`### ${title}`, '', ...items.map((item) => `- ${item}`), ''] : []);
  const price = (rates) => { const rate = baseRate(rates); return `${rate.input} / ${rate.cache_read ?? '—'} / ${rate.output}`; };
  return [
    ...list('需要確認的改價（輸入 / 快取讀取 / 輸出，美元／百萬 token）', held.map((h) => `\`${h.key}\`：${price(h.from)} → ${price(h.to)}（${h.problem}）`)),
    ...(held.length ? ['確認無誤後重新執行這個流程，在 `accept_held` 填入上面的名稱（多個用逗號分隔，全部填 `all`）。價格和這份通知不同時不會套用。', ''] : []),
    ...list('已更新', changed.map((key) => `\`${key}\``)),
    ...list('新模型', added.map((key) => `\`${key}\``)),
    ...list('只有一個來源，暫不收錄', unconfirmed.map((key) => `\`${key}\``)),
    ...list('無法解析', errors),
  ].join('\n') || '沒有變更。\n';
}

// 已發布的價格檔才有完整的歷史。main 內附的版本比較新時（例如新增別名），也不可以改寫它。
export function latest(published, bundled) {
  if (bundled.revision <= published.revision) return published;
  validate(bundled, published);
  return { ...bundled, generated_at: published.generated_at };
}

// 損壞時重新開始記錄，不讓每天的核對都停在這裡。
export function readPending(file, errors) {
  if (!existsSync(file)) return {};
  try {
    const pending = JSON.parse(readFileSync(file, 'utf8'));
    const isValid = pending && !Array.isArray(pending)
      && Object.values(pending).every((entry) => entry?.seen?.length === 2 && Array.isArray(entry.rates));
    if (isValid) return pending;
  } catch { /* 和格式不符的內容一起回報 */ }
  errors.push('待確認的紀錄已損壞，重新開始記錄');
  return {};
}

async function main(args) {
  const option = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
  const path = option('--book') ?? 'prices/v1.json';
  const now = Date.now();
  const errors = [];
  const read = (file) => JSON.parse(readFileSync(file, 'utf8'));
  let previous = read(path);
  if (option('--published')) previous = latest(read(option('--published')), previous);
  const { feed, official, litellm } = await loadSources(now, errors);
  // 看板只讀價格檔，待確認的改價另外存放。
  const waiting = path.replace(/[^/]+$/, 'pending.json');
  const before = readPending(waiting, errors);
  const accept = (option('--accept') ?? '').split(',').map((name) => name.trim()).filter(Boolean);
  const { book, report, pending } = update(previous, feed, confirmer(official, litellm), now, before, accept);
  validate(book, previous);
  const text = describe(report, errors);
  console.log(text);
  if (option('--report')) writeFileSync(option('--report'), text);
  if (args.includes('--write')) {
    writeFileSync(path, serialize(book));
    writeFileSync(waiting, `${JSON.stringify(pending, null, 2)}\n`);
  }
  if (process.env.GITHUB_OUTPUT) {
    writeFileSync(process.env.GITHUB_OUTPUT, `held=${report.held.length}\nrevision=${book.revision}\n`, { flag: 'a' });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv.slice(2));
