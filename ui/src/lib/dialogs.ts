import { open, save } from '@tauri-apps/plugin-dialog';
import { isTauri } from './api';

export async function pickFileForShare(): Promise<string | null> {
  if (!isTauri()) {
    return 'C:\\Users\\User\\Videos\\Demo_Render_4K.mp4';
  }
  const selected = await open({
    multiple: false,
    directory: false,
  });
  return typeof selected === 'string' ? selected : null;
}

export async function pickFolderForShare(): Promise<string | null> {
  if (!isTauri()) {
    return 'C:\\Users\\User\\Projects\\Footage_2026';
  }
  const selected = await open({
    multiple: false,
    directory: true,
  });
  return typeof selected === 'string' ? selected : null;
}

export async function pickTargetDirectory(defaultPath?: string): Promise<string | null> {
  if (!isTauri()) {
    return defaultPath || 'C:\\Users\\User\\Downloads\\qBitLocal';
  }
  const selected = await open({
    multiple: false,
    directory: true,
    defaultPath: defaultPath || undefined,
  });
  return typeof selected === 'string' ? selected : null;
}

export async function pickSaveInvitePath(defaultName: string): Promise<string | null> {
  const safeName = defaultName.replace(/[<>:"/\\|?*]+/g, '_').trim() || 'invite';
  const defaultFile = safeName.endsWith('.qbl') ? safeName : `${safeName}.qbl`;

  if (!isTauri()) {
    return `C:\\Users\\User\\Desktop\\${defaultFile}`;
  }

  const selected = await save({
    defaultPath: defaultFile,
    filters: [{ name: 'qBitLocal Invite', extensions: ['qbl'] }],
  });
  return typeof selected === 'string' ? selected : null;
}

export async function copyTextToClipboard(text: string): Promise<void> {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }
  // Fallback for restricted contexts
  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.style.position = 'fixed';
  textarea.style.opacity = '0';
  document.body.appendChild(textarea);
  textarea.select();
  document.execCommand('copy');
  document.body.removeChild(textarea);
}
