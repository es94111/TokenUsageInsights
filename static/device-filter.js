// 依電腦篩選的共用邏輯。畫面元件留在 app.js，這裡只放不依賴 DOM 的函式。

export const ALL_DEVICES = 'all';

// 網址可能被手動修改或來自舊書籤，格式不對就回到「全部電腦」。
export function normalizeDeviceParam(raw) {
  const value = String(raw || '').trim();
  return value === 'local' || /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value)
    ? value
    : ALL_DEVICES;
}

export function withDevice(path, device) {
  if (!device || device === ALL_DEVICES) return path;
  return `${path}${path.includes('?') ? '&' : '?'}device=${encodeURIComponent(device)}`;
}

// 後端以省略 device_id 代表本機。
export function findDevice(devices, deviceId) {
  return devices.find(device => (deviceId ? device.id === deviceId : device.is_local)) || null;
}

// 把選取值對應到清單中的電腦；'local' 和本機 ID 視為同一台。
export function resolveSelectedDevice(devices, selected) {
  if (selected === ALL_DEVICES) return null;
  return selected === 'local' ? findDevice(devices, null) : findDevice(devices, selected);
}

const STALE_AFTER_MS = 3 * 24 * 60 * 60 * 1000;

// 太久沒收到某一台的資料時要標示，否則舊數字看起來和最新的一樣。
export function isStaleDevice(device, now = Date.now()) {
  const published = Date.parse(device?.published_at || '');
  return Number.isFinite(published) && now - published > STALE_AFTER_MS;
}

// 今天只顯示時間，其他日子加上日期。
export function formatSyncTime(iso, now = new Date()) {
  const time = new Date(iso);
  if (Number.isNaN(time.getTime())) return '';
  const pad = value => String(value).padStart(2, '0');
  const clock = `${pad(time.getHours())}:${pad(time.getMinutes())}`;
  return time.toDateString() === now.toDateString()
    ? clock
    : `${time.getFullYear()}-${pad(time.getMonth() + 1)}-${pad(time.getDate())} ${clock}`;
}

// 各台小計，用量多的排前面。找不到名稱時顯示 ID，不可默默略過而讓小計對不上總數。
export function deviceUsageRows(devices, usage) {
  const total = usage.reduce((sum, item) => sum + (Number(item.total_tokens) || 0), 0);
  return usage
    .map(item => {
      const tokens = Number(item.total_tokens) || 0;
      const device = findDevice(devices, item.device_id);
      return {
        name: device?.name || item.device_id || 'local',
        staleSince: isStaleDevice(device) ? device.published_at : null,
        isLocal: !item.device_id,
        tokens,
        cost: Number(item.cost_usd) || 0,
        estimated: Number(item.estimated_cost_usd) || 0,
        unpriced: Number(item.unpriced_tokens) || 0,
        sessions: Number(item.total_sessions) || 0,
        percent: total > 0 ? (tokens / total) * 100 : 0,
      };
    })
    .sort((a, b) => b.tokens - a.tokens || a.name.localeCompare(b.name));
}
