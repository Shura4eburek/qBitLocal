import { describe, expect, it } from 'vitest';
import type { InvitePreviewDto } from './api';
import { inviteLine } from './inviteFile';
import { mockInvoke } from './mockApi';

describe('inviteLine', () => {
  it('берёт первую непустую строку файла .qbl', () => {
    expect(inviteLine('\uFEFF\r\n qbl1abc \r\nqbl-list1:AAAA\r\n')).toBe('qbl1abc');
    expect(inviteLine('qbl1abc')).toBe('qbl1abc');
    expect(inviteLine(' \n ')).toBe('');
  });
});

describe('invite_inspect с содержимым .qbl', () => {
  it('открывает файл со списком и сообщает об отброшенном списке', async () => {
    const line = 'qbl1mockinvite12345';
    const ok = await mockInvoke<InvitePreviewDto>('invite_inspect', { text: `${line}\nqbl-list1:AAAA\n` });
    expect(ok.files_known).toBe(true);
    expect(ok.list_rejected).toBe(false);
    const bad = await mockInvoke<InvitePreviewDto>('invite_inspect', { text: `${line}\nqbl-list1:bad\n` });
    expect(bad.list_rejected).toBe(true);
    expect(bad.files).toEqual([]);
    expect(bad.file_count).toBeGreaterThan(0);
  });
});
