import { describe, expect, it } from 'vitest';
import type { PeerDto } from './api';
import {
  connTypeBadgeVariant,
  formatRtt,
  peerDisplayName,
  peerProgressPercent,
  peerStateBadgeVariant,
  shortenEndpointId,
  sortPeers,
  summarizePeers,
} from './peers';

function makePeer(overrides: Partial<PeerDto> = {}): PeerDto {
  return {
    endpoint_id: '4f9a2c8e1b7d0e6a3c5f9b2d8a1e4c7f0b3d6a9c2e5f8b1d4a7c0e3f6b9a',
    nickname: 'Marina',
    conn_type: 'Direct',
    rtt_ms: 18,
    down_rate: 0,
    up_rate: 1_000_000,
    progress: 0.5,
    state: 'Active',
    ...overrides,
  };
}

describe('peers helpers', () => {
  it('shortens long endpoint IDs and keeps short ones intact', () => {
    expect(shortenEndpointId('abcdef1234567890wxyz')).toBe('abcdef…wxyz');
    expect(shortenEndpointId('  abcdef1234567890wxyz  ')).toBe('abcdef…wxyz');
    expect(shortenEndpointId('short123')).toBe('short123');
    expect(shortenEndpointId('12345678901')).toBe('12345678901');
  });

  it('resolves peer display name from nickname or falls back to shortened endpoint_id', () => {
    expect(peerDisplayName(makePeer({ nickname: '  Alex  ' }))).toEqual({
      label: 'Alex',
      isShortId: false,
    });

    expect(
      peerDisplayName(
        makePeer({
          nickname: null,
          endpoint_id: '2b6d9f3a7c1e5b8d0f4a8c2e6b9d3f7a',
        }),
      ),
    ).toEqual({
      label: '2b6d9f…3f7a',
      isShortId: true,
    });

    expect(
      peerDisplayName(
        makePeer({
          nickname: '   ',
          endpoint_id: '2b6d9f3a7c1e5b8d0f4a8c2e6b9d3f7a',
        }),
      ),
    ).toEqual({
      label: '2b6d9f…3f7a',
      isShortId: true,
    });
  });

  it('clamps and rounds peer progress percent', () => {
    expect(peerProgressPercent(null)).toBeNull();
    expect(peerProgressPercent(undefined)).toBeNull();
    expect(peerProgressPercent(Number.NaN)).toBeNull();
    expect(peerProgressPercent(-0.2)).toBe(0);
    expect(peerProgressPercent(0)).toBe(0);
    expect(peerProgressPercent(0.746)).toBe(75);
    expect(peerProgressPercent(1)).toBe(100);
    expect(peerProgressPercent(1.5)).toBe(100);
  });

  it('formats RTT for ru and en locales and handles invalid values', () => {
    expect(formatRtt(14, 'ru')).toBe('14 мс');
    expect(formatRtt(14.6, 'en')).toBe('15 ms');
    expect(formatRtt(0, 'ru')).toBe('0 мс');
    expect(formatRtt(null, 'ru')).toBe('—');
    expect(formatRtt(-5, 'en')).toBe('—');
    expect(formatRtt(Number.POSITIVE_INFINITY, 'en')).toBe('—');
  });

  it('sorts peers by state (Active → Queued → Idle), then throughput, progress, and name without mutating input', () => {
    const idle = makePeer({
      endpoint_id: 'peer-idle-aaaaaaaaaaaaaaaaaa',
      nickname: 'Zoe',
      state: 'Idle',
      up_rate: 0,
      down_rate: 0,
      progress: 0.9,
    });
    const queuedLow = makePeer({
      endpoint_id: 'peer-queued-1-aaaaaaaaaaaaaa',
      nickname: 'Bob',
      state: 'Queued',
      up_rate: 0,
      down_rate: 0,
      progress: 0.1,
    });
    const queuedHigh = makePeer({
      endpoint_id: 'peer-queued-2-aaaaaaaaaaaaaa',
      nickname: 'Alice',
      state: 'Queued',
      up_rate: 0,
      down_rate: 0,
      progress: 0.4,
    });
    const activeSlow = makePeer({
      endpoint_id: 'peer-active-slow-aaaaaaaaaaa',
      nickname: 'Dmitry',
      state: 'Active',
      up_rate: 5_000_000,
      down_rate: 0,
      progress: 0.2,
    });
    const activeFast = makePeer({
      endpoint_id: 'peer-active-fast-aaaaaaaaaaa',
      nickname: 'Marina',
      state: 'Active',
      up_rate: 12_000_000,
      down_rate: 3_000_000,
      progress: 0.7,
    });

    const input = [idle, queuedLow, activeSlow, queuedHigh, activeFast];
    const sorted = sortPeers(input);

    expect(sorted.map((p) => p.nickname)).toEqual([
      'Marina',
      'Dmitry',
      'Alice',
      'Bob',
      'Zoe',
    ]);
    // Input array must remain untouched
    expect(input.map((p) => p.nickname)).toEqual(['Zoe', 'Bob', 'Dmitry', 'Alice', 'Marina']);
  });

  it('maps peer states and connection types to badge variants', () => {
    expect(peerStateBadgeVariant('Active')).toBe('success');
    expect(peerStateBadgeVariant('Queued')).toBe('warning');
    expect(peerStateBadgeVariant('Idle')).toBe('neutral');

    expect(connTypeBadgeVariant('Direct')).toBe('success');
    expect(connTypeBadgeVariant('Relay')).toBe('warning');
    expect(connTypeBadgeVariant('Mixed')).toBe('accent');
    expect(connTypeBadgeVariant('None')).toBe('neutral');
  });

  it('summarizes peer counts by state', () => {
    const summary = summarizePeers([
      makePeer({ state: 'Active' }),
      makePeer({ state: 'Active' }),
      makePeer({ state: 'Queued' }),
      makePeer({ state: 'Idle' }),
    ]);
    expect(summary).toEqual({ total: 4, active: 2, queued: 1, idle: 1 });
  });
});
