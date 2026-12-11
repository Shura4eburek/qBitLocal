import type { ConnType, PeerDto, PeerState } from './api';
import type { FormatLocale } from './format';

const STATE_ORDER: Record<PeerState, number> = {
  Active: 0,
  Queued: 1,
  Idle: 2,
};

export interface PeerLabel {
  label: string;
  isShortId: boolean;
}

export interface PeersSummary {
  total: number;
  active: number;
  queued: number;
  idle: number;
}

/**
 * Shortens a long iroh EndpointId (hex/base32) for compact display.
 */
export function shortenEndpointId(endpointId: string, head = 6, tail = 4): string {
  const cleaned = endpointId.trim();
  if (cleaned.length <= head + tail + 1) {
    return cleaned;
  }
  return `${cleaned.slice(0, head)}…${cleaned.slice(-tail)}`;
}

/**
 * Returns the peer's display name (trimmed nickname or shortened endpoint_id).
 */
export function peerDisplayName(peer: Pick<PeerDto, 'endpoint_id' | 'nickname'>): PeerLabel {
  const nick = peer.nickname?.trim();
  if (nick) {
    return { label: nick, isShortId: false };
  }
  return { label: shortenEndpointId(peer.endpoint_id), isShortId: true };
}

/**
 * Converts a 0..1 progress fraction into a clamped 0..100 integer percentage.
 */
export function peerProgressPercent(progress: number | null | undefined): number | null {
  if (progress == null || !Number.isFinite(progress)) {
    return null;
  }
  const clamped = Math.min(Math.max(progress, 0), 1);
  return Math.round(clamped * 100);
}

/**
 * Formats RTT in milliseconds with a localized unit, or "—" when unknown.
 */
export function formatRtt(
  rttMs: number | null | undefined,
  locale: FormatLocale = 'ru',
): string {
  if (rttMs == null || !Number.isFinite(rttMs) || rttMs < 0) {
    return '—';
  }
  const rounded = Math.round(rttMs);
  return locale === 'ru' ? `${rounded} мс` : `${rounded} ms`;
}

/**
 * Deterministically sorts peers: Active → Queued → Idle,
 * then by combined throughput descending, progress descending, and name ascending.
 */
export function sortPeers(peers: readonly PeerDto[]): PeerDto[] {
  return [...peers].sort((a, b) => {
    const stateDiff = STATE_ORDER[a.state] - STATE_ORDER[b.state];
    if (stateDiff !== 0) return stateDiff;

    const rateA = Math.max(0, a.down_rate) + Math.max(0, a.up_rate);
    const rateB = Math.max(0, b.down_rate) + Math.max(0, b.up_rate);
    if (rateB !== rateA) return rateB - rateA;

    const progA = a.progress ?? -1;
    const progB = b.progress ?? -1;
    if (progB !== progA) return progB - progA;

    const nameA = peerDisplayName(a).label.toLowerCase();
    const nameB = peerDisplayName(b).label.toLowerCase();
    const nameCmp = nameA.localeCompare(nameB);
    if (nameCmp !== 0) return nameCmp;

    return a.endpoint_id.localeCompare(b.endpoint_id);
  });
}

export function peerStateBadgeVariant(state: PeerState): 'success' | 'warning' | 'neutral' {
  switch (state) {
    case 'Active':
      return 'success';
    case 'Queued':
      return 'warning';
    case 'Idle':
    default:
      return 'neutral';
  }
}

export function connTypeBadgeVariant(
  conn: ConnType,
): 'success' | 'warning' | 'accent' | 'neutral' {
  switch (conn) {
    case 'Direct':
      return 'success';
    case 'Relay':
      return 'warning';
    case 'Mixed':
      return 'accent';
    case 'None':
    default:
      return 'neutral';
  }
}

export function summarizePeers(peers: readonly PeerDto[]): PeersSummary {
  let active = 0;
  let queued = 0;
  let idle = 0;
  for (const p of peers) {
    if (p.state === 'Active') active += 1;
    else if (p.state === 'Queued') queued += 1;
    else idle += 1;
  }
  return { total: peers.length, active, queued, idle };
}
