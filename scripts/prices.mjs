#!/usr/bin/env node
// 每日核對官方價格並更新 prices/v1.json。所有電腦都只讀這個檔案。
//
// 規則：已經生效的價格不可修改，只能往後新增時段，所以新價格不會改到更早的用量。
// models.dev 提供完整價格，但必須與官方頁面或 LiteLLM 一致才採用；其餘變更列為待確認。
import { readFileSync, writeFileSync } from 'node:fs';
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
    const name = section.split('\n', 1)[0].replace(/\{#.*$/, '').replace(/[^\x20-\x7E]/g, '').trim();
    const table = section.match(/^Standard\s*<table>([\s\S]*?)<\/table>/m)?.[1] ?? '';
    const row = {};
    for (const [, cells] of table.matchAll(/<tr>([\s\S]*?)<\/tr>/g)) {
      const [label, ...values] = [...cells.matchAll(/<t[hd][^>]*>([\s\S]*?)<\/t[hd]>/g)].map((cell) => cell[1].replace(/\s+/g, ' ').trim());
      const field = [['Input price', 'input'], ['Output price', 'output'], ['Context caching price', 'cached']]
        .find(([title]) => label.startsWith(title))?.[1];
      if (field) row[field] = parsePrice(values.at(-1));
    }
    if (row.input && row.output) entries.set(officialKey(name), { name, ...row });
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

const ANTHROPIC_PAGE = 'https://platform.claude.com/docs/en/about-claude/pricing.md';
const OFFICIAL = {
  anthropic: [ANTHROPIC_PAGE, (md) => parseTableProvider(md, '## Model pricing')],
  openai: ['https://developers.openai.com/api/docs/pricing.md', (md) => parseTableProvider(md, '### Standard pricing data')],
  google: ['https://aistudio.google.com/docs/pricing.md', parseGooglePage],
  minimax: ['https://platform.minimax.io/docs/guides/pricing-paygo.md', parsePlainTable('### Official Models')],
  'ollama-cloud': ['https://ollama.com/pricing', parseOllamaPage],
  zai: ['https://docs.z.ai/guides/overview/pricing.md', parsePlainTable('## Models')],
  xai: ['https://docs.x.ai/developers/models.md', (md) => parseTableProvider(md, '### Text API Pricing')],
  'github-copilot': ['https://docs.github.com/en/copilot/reference/copilot-billing/models-and-pricing.md', parseCopilotPage],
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

// 第二個來源只列出基本價格，其他價格要靠彼此的比例與改價前後的差距檢查。
function suspicious(before, after) {
  const base = baseRate(after);
  if (!base.input || !base.output) return '價格為 0';
  for (const rate of after) {
    const name = [rate.mode, rate.min_prompt_tokens && `${rate.min_prompt_tokens} 以上`].filter(Boolean).join('、') || '基本價格';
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

// `confirm(key, rates)` 回傳第二個來源的名稱，沒有就回傳 null。
// `acceptAll` 只用來產生給人審核的版本。
export function update(book, feed, confirm, now, acceptAll = false) {
  const next = structuredClone(book);
  const report = { changed: [], added: [], held: [], unconfirmed: [] };
  const pending = {};
  for (const [key, offer] of Object.entries(feed)) {
    const known = next.models[key];
    const started = known?.periods.filter((period) => !period.from || Date.parse(period.from) <= now) ?? [];
    const current = started.at(-1);
    const sameNow = current && isDeepStrictEqual(current.rates, offer.current);
    if (!sameNow) {
      // 等待確認的期間，記住新價格是什麼時候出現的。
      const seen = book.pending?.[key] ?? [book.generated_at, iso(now)];
      const second = confirm(key, offer.current);
      const problem = suspicious(current?.rates, offer.current) ?? (second ? null : '沒有第二個來源確認');
      if (problem && !(acceptAll && known)) {
        if (known) pending[key] = seen;
        if (known) report.held.push({ key, problem, from: current.rates, to: offer.current });
        else report.unconfirmed.push(key);
        continue;
      }
      const source = second ? `models.dev 與 ${second}` : 'models.dev，經人工確認';
      // 只知道是在兩次檢查之間改的，這段期間的費用會標示為推估。晚幾天才確認時，
      // 從第一次看到的時間開始生效。新模型不知道更早有沒有改過價，之前的用量也標示為推估。
      started.push(known
        ? { from: seen[1], uncertain: seen, rates: offer.current, source }
        : { uncertain: ['2020-01-01T00:00:00Z', iso(now)], rates: offer.current, source });
    }
    // 還沒生效的價格沒有第二個來源可以核對，差距不合理時先不收錄。
    const future = [];
    for (const period of offer.future) {
      const problem = suspicious((future.at(-1) ?? started.at(-1)).rates, period.rates);
      if (problem) {
        report.held.push({ key, problem: `${period.from} 起，${problem}`, from: started.at(-1).rates, to: period.rates });
        break;
      }
      future.push(period);
    }
    const periods = [...started, ...future];
    const entry = { periods, ...(offer.notModeled.length && { not_modeled: offer.notModeled }) };
    if (isDeepStrictEqual(known, entry)) continue;
    next.models[key] = entry;
    (known ? report.changed : report.added).push(key);
  }
  // 來源移除的模型保留原價，過去的用量仍然需要。
  if (report.changed.length || report.added.length) next.revision += 1;
  next.generated_at = iso(now);
  if (Object.keys(pending).length) next.pending = pending;
  else delete next.pending;
  next.models = Object.fromEntries(Object.entries(next.models).sort(([a], [b]) => (a < b ? -1 : 1)));
  return { book: next, report };
}

const plainName = (name) => name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
const agrees = (rate, [input, output, cached]) => {
  const close = (a, b) => a === undefined || b === undefined || Math.abs(a - b) < 1e-9;
  return input !== undefined && Math.abs(rate.input - input) < 1e-9 && close(rate.output, output) && close(rate.cache_read, cached);
};

export function confirmer(official, litellm) {
  return (key, rates) => {
    const [platform, ...rest] = key.split('/');
    const id = rest.join('/');
    const rate = baseRate(rates);
    const page = official[platform];
    const named = (name) => page && [...page.values()].find((entry) => plainName(entry.name) === plainName(name));
    // Ollama 的頁面不列出版本標籤，例如 `deepseek-v4.1-flash:1017`。
    const listed = named(id) ?? (platform === 'ollama-cloud' ? named(id.split(':')[0]) : undefined);
    // 官方頁面列出不同價格時，不可以改用其他來源蓋過去。
    if (listed) return agrees(rate, [listed.input?.now, listed.output?.now, listed.cached?.now]) ? '官方頁面' : null;
    const usd = (value) => (value === undefined || value === null ? undefined : value * 1e6);
    const entry = PLATFORMS[platform](id).map((name) => litellm[name]).find(Boolean);
    const second = entry && [entry.input_cost_per_token, entry.output_cost_per_token, entry.cache_read_input_token_cost].map(usd);
    return second && agrees(rate, second) ? 'LiteLLM' : null;
  };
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
    const page = await download(url);
    official[platform] = parse(page);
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
    ...list('已更新', changed.map((key) => `\`${key}\``)),
    ...list('新模型', added.map((key) => `\`${key}\``)),
    ...list('只有一個來源，暫不收錄', unconfirmed.map((key) => `\`${key}\``)),
    ...list('無法解析', errors),
  ].join('\n') || '沒有變更。\n';
}

async function main(args) {
  const option = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
  const path = option('--book') ?? 'prices/v1.json';
  const now = Date.now();
  const errors = [];
  const { feed, official, litellm } = await loadSources(now, errors);
  const previous = JSON.parse(readFileSync(path, 'utf8'));
  const { book, report } = update(previous, feed, confirmer(official, litellm), now, args.includes('--accept-held'));
  const text = describe(report, errors);
  console.log(text);
  if (option('--report')) writeFileSync(option('--report'), text);
  if (args.includes('--write')) writeFileSync(path, serialize(book));
  if (process.env.GITHUB_OUTPUT) {
    writeFileSync(process.env.GITHUB_OUTPUT, `held=${report.held.length}\nrevision=${book.revision}\n`, { flag: 'a' });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv.slice(2));
