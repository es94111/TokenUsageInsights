import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ALL_DEVICES,
  deviceUsageRows,
  formatSyncTime,
  isStaleDevice,
  normalizeDeviceParam,
  resolveSelectedDevice,
  withDevice,
} from '../static/device-filter.js';

const LOCAL = '019b5a00-0000-7000-8000-00000000000a';
const REMOTE = '019b5a00-0000-7000-8000-00000000000b';
const devices = [
  { id: LOCAL, name: '實驗室 Windows', is_local: true },
  { id: REMOTE, name: 'MacBook', is_local: false },
];

test('device parameter accepts only local or a canonical id', () => {
  assert.equal(normalizeDeviceParam(REMOTE), REMOTE);
  assert.equal(normalizeDeviceParam('local'), 'local');
  for (const raw of [null, '', 'all', '../x', REMOTE.toUpperCase(), `${REMOTE}&a=1`]) {
    assert.equal(normalizeDeviceParam(raw), ALL_DEVICES);
  }
});

test('requests stay unchanged unless one device is selected', () => {
  assert.equal(withDevice('/api/all/dates', ALL_DEVICES), '/api/all/dates');
  assert.equal(withDevice('/api/all/dates', REMOTE), `/api/all/dates?device=${REMOTE}`);
  assert.equal(withDevice('/api/all/x?q=1', 'local'), '/api/all/x?q=1&device=local');
});

test('local alias and local id select the same computer', () => {
  assert.equal(resolveSelectedDevice(devices, 'local').id, LOCAL);
  assert.equal(resolveSelectedDevice(devices, LOCAL).id, LOCAL);
  assert.equal(resolveSelectedDevice(devices, REMOTE).name, 'MacBook');
  assert.equal(resolveSelectedDevice(devices, ALL_DEVICES), null);
  assert.equal(resolveSelectedDevice([], REMOTE), null);
});

test('subtotals keep every row and sort by usage', () => {
  const rows = deviceUsageRows(devices, [
    { device_id: null, total_tokens: 100, cost_usd: 1, total_sessions: 2 },
    { device_id: REMOTE, total_tokens: 300, cost_usd: 3, total_sessions: 1 },
    { device_id: 'removed-device', total_tokens: 0, cost_usd: 0, total_sessions: 1 },
  ]);
  assert.deepEqual(rows.map(row => row.name), ['MacBook', '實驗室 Windows', 'removed-device']);
  assert.deepEqual(rows.map(row => row.percent), [75, 25, 0]);
  assert.equal(rows[1].isLocal, true);
});

test('a computer is stale only after three days without new data', () => {
  const now = Date.parse('2026-12-27T00:00:00Z');
  assert.equal(isStaleDevice({ published_at: '2026-12-24T00:00:00Z' }, now), false);
  assert.equal(isStaleDevice({ published_at: '2026-12-23T23:59:59Z' }, now), true);
  // 本機沒有發布時間，也可能找不到電腦，都不算過期。
  assert.equal(isStaleDevice({ is_local: true }, now), false);
  assert.equal(isStaleDevice(null, now), false);
  const [row] = deviceUsageRows(
    [{ id: REMOTE, name: 'MacBook', published_at: '2020-01-01T00:00:00Z' }],
    [{ device_id: REMOTE, total_tokens: 1 }],
  );
  assert.equal(row.staleSince, '2020-01-01T00:00:00Z');
});

test('sync time shows the date only when it is not today', () => {
  const now = new Date(2026, 11, 27, 18, 0);
  assert.equal(formatSyncTime(new Date(2026, 11, 27, 9, 5).toISOString(), now), '09:05');
  assert.equal(formatSyncTime(new Date(2026, 11, 26, 23, 59).toISOString(), now), '2026-12-26 23:59');
  assert.equal(formatSyncTime('not a date', now), '');
});
