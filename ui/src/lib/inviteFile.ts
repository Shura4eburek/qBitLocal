import { api } from './api';
import { pickSaveInvitePath } from './dialogs';

/** First non-empty line: the invite itself. The rest of a `.qbl` file is its file list. */
export function inviteLine(text: string): string {
  const start = text.search(/[^\s\uFEFF]/);
  if (start < 0) return '';
  const end = text.slice(start).search(/[\r\n]/);
  return (end < 0 ? text.slice(start) : text.slice(start, start + end)).trim();
}

/** Asks where to save the `.qbl` of a share. False when the user cancelled. */
export async function saveShareInvite(id: string, name: string): Promise<boolean> {
  const path = await pickSaveInvitePath(name);
  if (!path) return false;
  await api.shareSaveInvite({ id, path });
  return true;
}
