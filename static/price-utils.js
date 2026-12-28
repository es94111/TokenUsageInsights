// 官方價格表與「未計價」的計算，不接觸畫面，方便單獨測試。

const startsBy = (period, now) => !period.from || Date.parse(period.from) <= now;

// 沒有模式、提示長度與時段條件的那一列才是基本價。
export function baseRate(rates) {
  return rates.find(rate => !rate.mode && !rate.min_prompt_tokens && !rate.weekday_hours_utc);
}

/** 每個模型一列；`periods` 由新到舊，每個時段都附上公告出處。 */
export function officialPriceRows(book, now = Date.now()) {
  return Object.entries(book?.models || {}).map(([key, { periods }]) => {
    const started = periods.filter(period => startsBy(period, now));
    const slash = key.indexOf('/');
    return {
      key,
      platform: key.slice(0, slash),
      model: key.slice(slash + 1),
      current: started.length ? baseRate(started[started.length - 1].rates) : null,
      changes: started.length - 1,
      next: periods.find(period => !startsBy(period, now)) || null,
      periods: periods.map(period => ({ ...period, active: period === started[started.length - 1] })).reverse(),
    };
  });
}

/** 忽略大小寫、空白與符號，`opus 5.6` 可以找到 `claude-opus-5-6`。 */
export function filterPriceRows(rows, query) {
  const plain = text => String(text).toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '');
  const wanted = plain(query);
  return wanted ? rows.filter(row => plain(row.key).includes(wanted)) : rows;
}

/** 單價最多六位小數，至少兩位。 */
export function formatUnitPrice(value) {
  if (value === undefined || value === null) return '—';
  const [whole, digits = ''] = String(Math.round(value * 1e6) / 1e6).split('.');
  return `$${whole}.${digits.padEnd(2, '0')}`;
}

/** 費用有多少只能推估：`none`、`some` 或 `all`。 */
export function estimatedState(cost, estimatedCost) {
  // 加總會有極小的誤差，差不到 0.01% 就視為全部。
  if (!(Number(estimatedCost) > 0)) return 'none';
  return Number(estimatedCost) >= Number(cost) * 0.9999 ? 'all' : 'some';
}

/**
 * 沒有官方價格的用量不可以顯示成 $0。
 * `none`：全部都有價格；`some`：費用不含其中一部分；`all`：完全沒有價格。
 */
export function unpricedState(cost, unpricedTokens) {
  if (!(Number(unpricedTokens) > 0)) return 'none';
  return Number(cost) > 0 ? 'some' : 'all';
}
