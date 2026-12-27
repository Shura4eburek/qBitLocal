import type { AppError, AppErrorCode } from './api';
import { t, type Locale } from './i18n';
import { toast } from './ui';

const KNOWN_CODES: ReadonlySet<string> = new Set<AppErrorCode>([
  'InvalidInvite',
  'NotFound',
  'DiskFull',
  'RoomFull',
  'Cancelled',
  'RoomNotFound',
  'FriendCodeInvalid',
  'FriendCodeOwn',
  'FriendCodeUsed',
  'FriendCodeExpired',
  'FriendCodeRevoked',
  'FriendCodeInRoomField',
  'RoomIdInFriendField',
  'InviteInFriendField',
  'FriendCodeInInviteField',
  'FriendRemoved',
  'Io',
  'Network',
  'Internal',
]);

export function isAppError(err: unknown): err is AppError {
  return (
    typeof err === 'object' &&
    err !== null &&
    'code' in err &&
    typeof (err as { code?: unknown }).code === 'string' &&
    'message' in err &&
    typeof (err as { message?: unknown }).message === 'string'
  );
}

export function getErrorCode(err: unknown): AppErrorCode | null {
  if (isAppError(err) && KNOWN_CODES.has(err.code)) {
    return err.code as AppErrorCode;
  }
  return null;
}

export function formatAppError(err: unknown, explicitLocale?: Locale): string {
  const code = getErrorCode(err);
  if (code) {
    return t(`errors.${code}`, undefined, explicitLocale);
  }
  if (isAppError(err) && err.message) {
    return err.message;
  }
  if (err instanceof Error && err.message) {
    return err.message;
  }
  if (typeof err === 'string' && err.trim()) {
    return err;
  }
  return t('errors.Internal', undefined, explicitLocale);
}

export function notifyError(err: unknown, title?: string): void {
  const message = formatAppError(err);
  toast.error(message, title ? { title } : undefined);
}
