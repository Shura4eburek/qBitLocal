import type { UnlistenFn } from '@tauri-apps/api/event';
import type {
  AppError,
  DownloadDto,
  FriendAddResult,
  FriendCodeDto,
  FriendDto,
  FriendRedeemDto,
  FriendRemovedEvent,
  IdentityDto,
  InvitePreviewDto,
  NetStatus,
  OnlinePeerDto,
  PeerDto,
  PeersUpdateEvent,
  RoomDto,
  RoomEventDto,
  RoomFileDto,
  Settings,
  ShareDto,
  TransferProgressItem,
  TransferStateEvent,
} from './api';

type Listener<T = unknown> = (payload: T) => void;

const GiB = 1024 ** 3;
const MiB = 1024 ** 2;

const listeners = new Map<string, Set<Listener>>();
let tickHandle: ReturnType<typeof setInterval> | null = null;
let tickCount = 0;
let watchedPeersId: string | null = null;
let idSeq = 1;

function makeError(code: AppError['code'], message: string): AppError {
  return { code, message };
}

function nowMs(): number {
  return Date.now();
}

function basename(path: string): string {
  const cleaned = path.replace(/[\\/]+$/, '');
  const parts = cleaned.split(/[\\/]/);
  return parts[parts.length - 1] || cleaned || 'Untitled';
}

interface MockShareRecord extends ShareDto {
  preparingDone: number;
  upRate: number;
  peers: number;
  inviteText: string;
}

interface MockDownloadRecord extends DownloadDto {
  downRate: number;
  upRate: number;
  peers: number;
}

let mockSettings: Settings = {
  autostart: false,
  start_minimized: true,
  close_to_tray: true,
  download_dir: 'C:\\Users\\User\\Downloads\\qBitLocal',
  download_limit_kbps: 0,
  upload_limit_kbps: 0,
  max_connections_total: 100,
  max_peers_per_share: 8,
  idle_disconnect_min: 5,
  relay_url: null,
  use_dht: false,
  theme: 'system',
  language: 'ru',
  notifications: true,
  keep_seeding_after_complete: true,
  onboarded: true,
};

// Значения сетевых параметров на момент запуска (для app_restart_required)
let bootRelayUrl: string | null = mockSettings.relay_url;
let bootUseDht = mockSettings.use_dht;

let mockIdentity: IdentityDto = {
  endpoint_id: '7k4m2p9x3v8n2q5w1r6y0t4b8c3f9h2j5k7m1n4p6q8r2s5t7v9w',
  nickname: 'Alex',
};

const mockNetStatus: NetStatus = {
  online: true,
  relay_url: null,
  home_relay: 'https://euw1-1.relay.iroh.network.',
  direct_addrs_count: 3,
};

const shares = new Map<string, MockShareRecord>([
  [
    'share-4k-archive',
    {
      id: 'share-4k-archive',
      name: 'Studio_RAW_Footage_4K',
      totalSize: Math.round(14.8 * GiB),
      fileCount: 18,
      state: 'Active',
      createdAt: nowMs() - 42 * 60_000,
      uploadedBytes: Math.round(6.4 * GiB),
      connType: 'Direct',
      preparingDone: Math.round(14.8 * GiB),
      upRate: Math.round(28.4 * MiB),
      peers: 3,
      inviteText: 'qbl1mfxgg3dfmvzgs43fmr2xi3dfoj2g64tdmvsgg3dfmvzgs43f',
    },
  ],
  [
    'share-build-iso',
    {
      id: 'share-build-iso',
      name: 'Release_v2.4_Linux_x64.iso',
      totalSize: Math.round(4.2 * GiB),
      fileCount: 1,
      state: 'Paused',
      createdAt: nowMs() - 3 * 3600_000,
      uploadedBytes: Math.round(1.9 * GiB),
      connType: 'Relay',
      preparingDone: Math.round(4.2 * GiB),
      upRate: 0,
      peers: 0,
      inviteText: 'qbl1orugk4tfoj2g64tdmvsgg3dfmvzgs43fmr2xi3dfoj2g64td',
    },
  ],
]);

const downloads = new Map<string, MockDownloadRecord>([
  [
    'dl-game-assets',
    {
      id: 'dl-game-assets',
      name: 'Unreal_Environment_Pack_v3',
      totalBytes: Math.round(6.2 * GiB),
      downloadedBytes: Math.round(2.35 * GiB),
      targetDir: mockSettings.download_dir,
      state: 'Downloading',
      connType: 'Direct',
      createdAt: nowMs() - 6 * 60_000,
      downRate: Math.round(54.2 * MiB),
      upRate: Math.round(8.1 * MiB),
      peers: 2,
    },
  ],
  [
    'dl-podcast-master',
    {
      id: 'dl-podcast-master',
      name: 'Podcast_Ep42_Master.wav',
      totalBytes: Math.round(1.15 * GiB),
      downloadedBytes: Math.round(0.41 * GiB),
      targetDir: mockSettings.download_dir,
      state: 'Downloading',
      connType: 'Relay',
      createdAt: nowMs() - 14 * 60_000,
      downRate: Math.round(6.8 * MiB),
      upRate: 0,
      peers: 1,
    },
  ],
  [
    'dl-queued-backup',
    {
      id: 'dl-queued-backup',
      name: 'Studio_RAW_Selects_Day2.tar',
      totalBytes: Math.round(9.4 * GiB),
      downloadedBytes: 0,
      targetDir: mockSettings.download_dir,
      state: 'Queued',
      connType: 'Relay',
      createdAt: nowMs() - 2 * 60_000,
      queuePos: 2,
      downRate: 0,
      upRate: 0,
      peers: 1,
    },
  ],
  [
    'dl-design-kit',
    {
      id: 'dl-design-kit',
      name: 'Brand_Guidelines_2026.zip',
      totalBytes: Math.round(340 * MiB),
      downloadedBytes: Math.round(340 * MiB),
      targetDir: mockSettings.download_dir,
      state: 'Completed',
      connType: 'Direct',
      createdAt: nowMs() - 55 * 60_000,
      downRate: 0,
      upRate: 0,
      peers: 0,
    },
  ],
]);

function nowSec(): number {
  return Math.floor(Date.now() / 1000);
}

interface MockRoomRecord {
  id: string;
  id_text: string;
  name: string;
  member_limit: number;
  unread_count: number;
  online: OnlinePeerDto[];
  events: RoomEventDto[];
  files: RoomFileDto[];
  nextLamport: number;
}

const PEER_MARINA: OnlinePeerDto = {
  endpoint_id: '4f9a2c8e1b7d0e6a3c5f9b2d8a1e4c7f0b3d6a9c2e5f8b1d4a7c0e3f6b9a',
  nickname: 'Marina',
};
const PEER_DMITRY: OnlinePeerDto = {
  endpoint_id: '8c3e7a1d5b9f2c6e0a4d8b1f5c9e3a7d1b5f9c2e6a0d4b8f1c5e9a3d7b2c',
  nickname: 'Dmitry',
};
const PEER_IGOR: OnlinePeerDto = {
  endpoint_id: '5c8e2a6d0b4f8c1e5a9d3b7f0c4e8a2d6b9f3c7e1a5d9b2f6c0e4a8d2b5f',
  nickname: 'Igor',
};
const PEER_ELENA: OnlinePeerDto = {
  endpoint_id: '6a0c4e8b2d5f9a3c7e1b6d0f4a8c2e5b9d3f7a1c6e0b4d8f2a5c9e3b7d1f',
  nickname: 'Elena',
};

function makeEventId(roomId: string, seq: number): string {
  return `${roomId}-ev-${String(seq).padStart(6, '0')}`;
}

function buildStudioRoom(): MockRoomRecord {
  const roomId = 'room-friends-studio';
  const baseTime = nowSec() - 36 * 3600;
  const events: RoomEventDto[] = [];
  let seq = 0;

  const pushEvent = (
    author: OnlinePeerDto,
    mine: boolean,
    offsetSec: number,
    body: RoomEventDto['body'],
  ): RoomEventDto => {
    seq += 1;
    const ev: RoomEventDto = {
      id: makeEventId(roomId, seq),
      room: roomId,
      author: author.endpoint_id,
      author_nickname: author.nickname,
      lamport: seq,
      wall_time: baseTime + offsetSec,
      mine,
      body,
      dm: null,
      delivered: null,
    };
    events.push(ev);
    return ev;
  };

  const me: OnlinePeerDto = {
    endpoint_id: mockIdentity.endpoint_id,
    nickname: mockIdentity.nickname,
  };

  pushEvent(me, true, 0, { type: 'Meta', name: 'Монтаж и исходники', member_limit: 20 });
  pushEvent(me, true, 5, { type: 'Join', nickname: me.nickname });
  pushEvent(PEER_MARINA, false, 180, { type: 'Join', nickname: PEER_MARINA.nickname });
  pushEvent(PEER_DMITRY, false, 420, { type: 'Join', nickname: PEER_DMITRY.nickname });
  pushEvent(PEER_ELENA, false, 700, { type: 'Join', nickname: PEER_ELENA.nickname });

  const script: Array<{ who: OnlinePeerDto; mine: boolean; text: string }> = [
    { who: PEER_MARINA, mine: false, text: 'Привет! Комната поднялась, пинг напрямую 14 мс.' },
    { who: me, mine: true, text: 'Отлично, теперь не нужно заливать 15 ГБ в облако ради пары клипов.' },
    { who: PEER_DMITRY, mine: false, text: 'Я закинул гайдлайны и шрифты, сейчас проверю архив.' },
    { who: PEER_ELENA, mine: false, text: 'А история подтянется, если я выйду на пару часов?' },
    { who: me, mine: true, text: 'Да, синхронизация сама догонит пропущенные события у тех, кто в сети.' },
    { who: PEER_MARINA, mine: false, text: 'Проверяю звук на 4-й сцене — чуть подрезала шум на фоне.' },
    { who: PEER_DMITRY, mine: false, text: 'Супер, можно оставить -14 LUFS для превью.' },
    { who: me, mine: true, text: 'Загружу пакет LUT чуть позже, как дособеру экспорт.' },
    { who: PEER_MARINA, mine: false, text: 'У кого-нибудь осталась исходная дорожка диктора из дубля 2?' },
    { who: PEER_ELENA, mine: false, text: 'У меня есть, вечером выложу прямо сюда.' },
    { who: PEER_DMITRY, mine: false, text: 'Кстати, скорость через локальный роутер почти гигабит.' },
    { who: me, mine: true, text: 'QUIC напрямую хорошо держит канал, без просадок.' },
    { who: PEER_MARINA, mine: false, text: 'Закончила цветокор первой части, перехожу ко второй.' },
    { who: PEER_DMITRY, mine: false, text: 'Отлично, логотип в интро оставляем светлым?' },
    { who: me, mine: true, text: 'Да, на тёмном фоне смотрится чище.' },
    { who: PEER_MARINA, mine: false, text: 'Добавила титры в конце и проверила тайминги.' },
    { who: PEER_ELENA, mine: false, text: 'Посмотрела превью — переходы между планами супер плавные.' },
    { who: PEER_DMITRY, mine: false, text: 'Только на 02:14 чуть подправить отступ подписи.' },
    { who: PEER_MARINA, mine: false, text: 'Поправила! Перерендериваю финальный кусок.' },
    { who: me, mine: true, text: 'Спасибо, как будет готово — кидай в файлы комнаты.' },
    { who: PEER_DMITRY, mine: false, text: 'Ребят, я переименовал папки по датам, чтобы не путаться.' },
    { who: me, mine: true, text: 'Поддерживаю, YYYY-MM-DD самый удобный формат.' },
    { who: PEER_MARINA, mine: false, text: 'У меня рендер на 65%, осталось минут пять.' },
    { who: PEER_ELENA, mine: false, text: 'Ок, я пока отойду на созвон, вернусь позже.' },
    { who: PEER_DMITRY, mine: false, text: 'Не забудь потом глянуть финальные обложки.' },
    { who: me, mine: true, text: 'Я уже выложил пакет LUT, забирайте кто красит.' },
    { who: PEER_MARINA, mine: false, text: 'Забрала LUT, Rec709_Film идеально лёг на кадры с Sony.' },
    { who: PEER_DMITRY, mine: false, text: 'Ага, кожа выглядит естественно.' },
    { who: me, mine: true, text: 'Если нужен вариант под S-Log3 — могу докинуть отдельным файлом.' },
    { who: PEER_MARINA, mine: false, text: 'Да, пригодится для бэкстейджа!' },
    { who: PEER_DMITRY, mine: false, text: 'Проверяю контрольные суммы — всё совпало до байта.' },
    { who: me, mine: true, text: 'BLAKE3 проверяет чанки на лету, так что битых файлов не будет.' },
    { who: PEER_MARINA, mine: false, text: 'Готово! Выкладываю финальную сборку v4.' },
    { who: PEER_DMITRY, mine: false, text: 'Вижу файл в списке, ставлю на скачивание.' },
    { who: me, mine: true, text: 'Подожду пару минут и тоже заберу, заодно помогу раздавать.' },
    { who: PEER_MARINA, mine: false, text: 'Классно, втроём вообще мгновенно разойдётся.' },
    { who: PEER_DMITRY, mine: false, text: 'У меня уже 40%, тянет 50 МБ/с.' },
    { who: me, mine: true, text: 'Круто! После проверки закроем задачу по этому ролику.' },
    { who: PEER_MARINA, mine: false, text: 'Если что, я в сети до вечера.' },
    { who: PEER_DMITRY, mine: false, text: 'Глянь потом 03:40 — там переход идеальный получился.' },
    { who: PEER_MARINA, mine: false, text: 'Кстати, на завтра нужен ещё тизер на 15 секунд.' },
    { who: PEER_DMITRY, mine: false, text: 'Скину раскадровку утром сюда же.' },
  ];

  const brandHash = 'b3-brand-guidelines-2026';
  const lutsHash = 'b3-studio-luts-pack';
  const editV4Hash = 'b3-final-edit-v4-prores';

  let offset = 1200;
  script.forEach((item, idx) => {
    offset += 2400 + (idx % 5) * 310;
    pushEvent(item.who, item.mine, offset, { type: 'Chat', text: item.text });

    if (idx === 2) {
      offset += 45;
      pushEvent(PEER_DMITRY, false, offset, {
        type: 'FileShared',
        root_hash: brandHash,
        name: 'Brand_Guidelines_2026.zip',
        size: Math.round(340 * MiB),
        file_count: 1,
      });
    } else if (idx === 23) {
      offset += 90;
      pushEvent(PEER_ELENA, false, offset, { type: 'Leave' });
    } else if (idx === 25) {
      offset += 60;
      pushEvent(me, true, offset, {
        type: 'FileShared',
        root_hash: lutsHash,
        name: 'Studio_LUTs_Pack',
        size: Math.round(48 * MiB),
        file_count: 14,
      });
    } else if (idx === 32) {
      offset += 35;
      pushEvent(PEER_MARINA, false, offset, {
        type: 'FileShared',
        root_hash: editV4Hash,
        name: 'Final_Edit_v4_ProRes.mov',
        size: Math.round(2.4 * GiB),
        file_count: 1,
      });
    }
  });

  // Shift timestamps so the latest message is ~3 minutes ago
  const latestWall = events[events.length - 1]?.wall_time ?? nowSec();
  const shift = nowSec() - 180 - latestWall;
  for (const ev of events) {
    ev.wall_time += shift;
  }

  const brandEv = events.find(
    (e) => e.body.type === 'FileShared' && e.body.root_hash === brandHash,
  );
  const lutsEv = events.find((e) => e.body.type === 'FileShared' && e.body.root_hash === lutsHash);
  const editV4Ev = events.find(
    (e) => e.body.type === 'FileShared' && e.body.root_hash === editV4Hash,
  );

  const files: RoomFileDto[] = [
    {
      root_hash: editV4Hash,
      name: 'Final_Edit_v4_ProRes.mov',
      size: Math.round(2.4 * GiB),
      file_count: 1,
      author: PEER_MARINA.endpoint_id,
      author_nickname: PEER_MARINA.nickname,
      wall_time: editV4Ev?.wall_time ?? nowSec() - 1200,
      mine: false,
      download_id: null,
    },
    {
      root_hash: lutsHash,
      name: 'Studio_LUTs_Pack',
      size: Math.round(48 * MiB),
      file_count: 14,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      wall_time: lutsEv?.wall_time ?? nowSec() - 3600,
      mine: true,
      download_id: null,
    },
    {
      root_hash: brandHash,
      name: 'Brand_Guidelines_2026.zip',
      size: Math.round(340 * MiB),
      file_count: 1,
      author: PEER_DMITRY.endpoint_id,
      author_nickname: PEER_DMITRY.nickname,
      wall_time: brandEv?.wall_time ?? nowSec() - 7200,
      mine: false,
      download_id: 'dl-design-kit',
    },
  ];

  return {
    id: roomId,
    id_text: 'qbl-7k4m2p-9x3v8n-2q5w1r-6y0t4b',
    name: 'Монтаж и исходники',
    member_limit: 20,
    unread_count: 2,
    online: [me, PEER_MARINA, PEER_DMITRY],
    events,
    files,
    nextLamport: seq + 1,
  };
}

function buildGameNightRoom(): MockRoomRecord {
  const roomId = 'room-game-night';
  const now = nowSec();
  const me: OnlinePeerDto = {
    endpoint_id: mockIdentity.endpoint_id,
    nickname: mockIdentity.nickname,
  };
  const modpackHash = 'b3-modpack-season5';

  const events: RoomEventDto[] = [
    {
      id: makeEventId(roomId, 1),
      room: roomId,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      lamport: 1,
      wall_time: now - 18_000,
      mine: false,
      body: { type: 'Meta', name: 'Пятничные катки', member_limit: 10 },
      dm: null,
      delivered: null,
    },
    {
      id: makeEventId(roomId, 2),
      room: roomId,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      lamport: 2,
      wall_time: now - 17_900,
      mine: false,
      body: { type: 'Join', nickname: PEER_IGOR.nickname },
      dm: null,
      delivered: null,
    },
    {
      id: makeEventId(roomId, 3),
      room: roomId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 3,
      wall_time: now - 14_400,
      mine: true,
      body: { type: 'Join', nickname: me.nickname },
      dm: null,
      delivered: null,
    },
    {
      id: makeEventId(roomId, 4),
      room: roomId,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      lamport: 4,
      wall_time: now - 9_200,
      mine: false,
      body: { type: 'Chat', text: 'Собрал обновлённый модпак на пятницу, без лишнего мусора.' },
      dm: null,
      delivered: null,
    },
    {
      id: makeEventId(roomId, 5),
      room: roomId,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      lamport: 5,
      wall_time: now - 9_150,
      mine: false,
      body: {
        type: 'FileShared',
        root_hash: modpackHash,
        name: 'Modpack_Season5.zip',
        size: Math.round(612 * MiB),
        file_count: 1,
      },
      dm: null,
      delivered: null,
    },
    {
      id: makeEventId(roomId, 6),
      room: roomId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 6,
      wall_time: now - 5_400,
      mine: true,
      body: { type: 'Chat', text: 'Отлично, вечером скачаю и проверим сервер в 20:00.' },
      dm: null,
      delivered: null,
    },
  ];

  const files: RoomFileDto[] = [
    {
      root_hash: modpackHash,
      name: 'Modpack_Season5.zip',
      size: Math.round(612 * MiB),
      file_count: 1,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      wall_time: now - 9_150,
      mine: false,
      download_id: null,
    },
  ];

  return {
    id: roomId,
    id_text: 'qbl-3c8f1h-5j7m9p-2r4t6v-8w0y2z',
    name: 'Пятничные катки',
    member_limit: 10,
    unread_count: 0,
    online: [me, PEER_IGOR],
    events,
    files,
    nextLamport: 7,
  };
}

const mockRooms = new Map<string, MockRoomRecord>();
{
  const studio = buildStudioRoom();
  const game = buildGameNightRoom();
  mockRooms.set(studio.id, studio);
  mockRooms.set(game.id, game);
}

function makeDmId(endpointId: string): string {
  return `dm-${endpointId}`;
}

function buildMarinaDm(): { friend: FriendDto; dm: MockRoomRecord } {
  const friendEndpointId = PEER_MARINA.endpoint_id;
  const dmId = makeDmId(friendEndpointId);
  const now = nowSec();
  const me: OnlinePeerDto = {
    endpoint_id: mockIdentity.endpoint_id,
    nickname: mockIdentity.nickname,
  };
  const audioHash = 'b3-dm-scene02-dialogue-clean';

  const events: RoomEventDto[] = [
    {
      id: makeEventId(dmId, 1),
      room: dmId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 1,
      wall_time: now - 7_200,
      mine: true,
      body: { type: 'Join', nickname: me.nickname },
      dm: friendEndpointId,
      delivered: true,
    },
    {
      id: makeEventId(dmId, 2),
      room: dmId,
      author: PEER_MARINA.endpoint_id,
      author_nickname: PEER_MARINA.nickname,
      lamport: 2,
      wall_time: now - 7_180,
      mine: false,
      body: { type: 'Join', nickname: PEER_MARINA.nickname },
      dm: friendEndpointId,
      delivered: null,
    },
    {
      id: makeEventId(dmId, 3),
      room: dmId,
      author: PEER_MARINA.endpoint_id,
      author_nickname: PEER_MARINA.nickname,
      lamport: 3,
      wall_time: now - 3_800,
      mine: false,
      body: {
        type: 'Chat',
        text: 'Привет! Проверила личку — работает напрямую без общей комнаты.',
      },
      dm: friendEndpointId,
      delivered: null,
    },
    {
      id: makeEventId(dmId, 4),
      room: dmId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 4,
      wall_time: now - 3_600,
      mine: true,
      body: { type: 'Chat', text: 'Отлично! Скинешь сюда черновой звук для второй сцены?' },
      dm: friendEndpointId,
      delivered: true,
    },
    {
      id: makeEventId(dmId, 5),
      room: dmId,
      author: PEER_MARINA.endpoint_id,
      author_nickname: PEER_MARINA.nickname,
      lamport: 5,
      wall_time: now - 3_400,
      mine: false,
      body: {
        type: 'FileShared',
        root_hash: audioHash,
        name: 'Scene02_Dialogue_Clean.wav',
        size: Math.round(128 * MiB),
        file_count: 1,
      },
      dm: friendEndpointId,
      delivered: null,
    },
    {
      id: makeEventId(dmId, 6),
      room: dmId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 6,
      wall_time: now - 2_900,
      mine: true,
      body: { type: 'Chat', text: 'Забрал, сейчас подставлю на таймлайн.' },
      dm: friendEndpointId,
      delivered: true,
    },
    {
      id: makeEventId(dmId, 7),
      room: dmId,
      author: PEER_MARINA.endpoint_id,
      author_nickname: PEER_MARINA.nickname,
      lamport: 7,
      wall_time: now - 420,
      mine: false,
      body: { type: 'Chat', text: 'Ещё поправила уровень на 01:18, глянь как звучит.' },
      dm: friendEndpointId,
      delivered: null,
    },
    {
      id: makeEventId(dmId, 8),
      room: dmId,
      author: PEER_MARINA.endpoint_id,
      author_nickname: PEER_MARINA.nickname,
      lamport: 8,
      wall_time: now - 180,
      mine: false,
      body: { type: 'Chat', text: 'Если всё ок — соберу финальный мастер вечером.' },
      dm: friendEndpointId,
      delivered: null,
    },
  ];

  const files: RoomFileDto[] = [
    {
      root_hash: audioHash,
      name: 'Scene02_Dialogue_Clean.wav',
      size: Math.round(128 * MiB),
      file_count: 1,
      author: PEER_MARINA.endpoint_id,
      author_nickname: PEER_MARINA.nickname,
      wall_time: now - 3_400,
      mine: false,
      download_id: null,
    },
  ];

  const friend: FriendDto = {
    endpoint_id: friendEndpointId,
    short_id: friendEndpointId.slice(0, 6),
    nickname: PEER_MARINA.nickname,
    alias: null,
    online: true,
    unread_count: 2,
    removed_by_peer: false,
    added_at: now - 5 * 86_400,
    dm_id: dmId,
  };

  const dm: MockRoomRecord = {
    id: dmId,
    id_text: '',
    name: PEER_MARINA.nickname,
    member_limit: 2,
    unread_count: 2,
    online: [me, PEER_MARINA],
    events,
    files,
    nextLamport: 9,
  };

  return { friend, dm };
}

function buildIgorDm(): { friend: FriendDto; dm: MockRoomRecord } {
  const friendEndpointId = PEER_IGOR.endpoint_id;
  const dmId = makeDmId(friendEndpointId);
  const now = nowSec();
  const me: OnlinePeerDto = {
    endpoint_id: mockIdentity.endpoint_id,
    nickname: mockIdentity.nickname,
  };
  const cfgHash = 'b3-dm-server-config-s5';

  const events: RoomEventDto[] = [
    {
      id: makeEventId(dmId, 1),
      room: dmId,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      lamport: 1,
      wall_time: now - 86_400,
      mine: false,
      body: { type: 'Join', nickname: PEER_IGOR.nickname },
      dm: friendEndpointId,
      delivered: null,
    },
    {
      id: makeEventId(dmId, 2),
      room: dmId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 2,
      wall_time: now - 86_380,
      mine: true,
      body: { type: 'Join', nickname: me.nickname },
      dm: friendEndpointId,
      delivered: true,
    },
    {
      id: makeEventId(dmId, 3),
      room: dmId,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      lamport: 3,
      wall_time: now - 42_000,
      mine: false,
      body: { type: 'Chat', text: 'Скинул конфиг сервера, вечером подниму хост.' },
      dm: friendEndpointId,
      delivered: null,
    },
    {
      id: makeEventId(dmId, 4),
      room: dmId,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      lamport: 4,
      wall_time: now - 41_940,
      mine: false,
      body: {
        type: 'FileShared',
        root_hash: cfgHash,
        name: 'Server_Config_Season5.zip',
        size: Math.round(18 * MiB),
        file_count: 4,
      },
      dm: friendEndpointId,
      delivered: null,
    },
    {
      id: makeEventId(dmId, 5),
      room: dmId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 5,
      wall_time: now - 40_800,
      mine: true,
      body: { type: 'Chat', text: 'Супер, конфиг получил!' },
      dm: friendEndpointId,
      delivered: true,
    },
    {
      id: makeEventId(dmId, 6),
      room: dmId,
      author: me.endpoint_id,
      author_nickname: me.nickname,
      lamport: 6,
      wall_time: now - 900,
      mine: true,
      body: { type: 'Chat', text: 'Напиши, как будешь в сети — проверим коннект.' },
      dm: friendEndpointId,
      delivered: false,
    },
  ];

  const files: RoomFileDto[] = [
    {
      root_hash: cfgHash,
      name: 'Server_Config_Season5.zip',
      size: Math.round(18 * MiB),
      file_count: 4,
      author: PEER_IGOR.endpoint_id,
      author_nickname: PEER_IGOR.nickname,
      wall_time: now - 41_940,
      mine: false,
      download_id: null,
    },
  ];

  const friend: FriendDto = {
    endpoint_id: friendEndpointId,
    short_id: friendEndpointId.slice(0, 6),
    nickname: PEER_IGOR.nickname,
    alias: null,
    online: false,
    unread_count: 0,
    removed_by_peer: false,
    added_at: now - 2 * 86_400,
    dm_id: dmId,
  };

  const dm: MockRoomRecord = {
    id: dmId,
    id_text: '',
    name: PEER_IGOR.nickname,
    member_limit: 2,
    unread_count: 0,
    online: [me],
    events,
    files,
    nextLamport: 7,
  };

  return { friend, dm };
}

const mockFriends = new Map<string, FriendDto>();
const mockDmRooms = new Map<string, MockRoomRecord>();
{
  const marina = buildMarinaDm();
  const igor = buildIgorDm();
  mockFriends.set(marina.friend.endpoint_id, marina.friend);
  mockDmRooms.set(marina.dm.id, marina.dm);
  mockFriends.set(igor.friend.endpoint_id, igor.friend);
  mockDmRooms.set(igor.dm.id, igor.dm);
}

const mockFriendCodes = new Map<string, FriendCodeDto>([
  [
    'a1b2c3d4e5f60718293a4b5c6d7e8f90',
    {
      token: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
      text: 'qblf1mfxgg3dfmvzgs43fmr2xi3dfoj2g64tdmvsgg3dfmvzgs43fmr2xi3df',
      created_at: nowSec() - 3_600,
      expires_at: nowSec() + 7 * 86_400 - 3_600,
    },
  ],
]);

const mockFriendPending = new Map<string, FriendRedeemDto>([
  [
    '9e1b5d7f3a8c2e6b0d4f9a1c5e8b3d7f2a6c0e4b8d1f5a9c3e7b2d6f0a4c',
    {
      creator: '9e1b5d7f3a8c2e6b0d4f9a1c5e8b3d7f2a6c0e4b8d1f5a9c3e7b2d6f0a4c',
      added_at: nowSec() - 900,
      last_error: null,
    },
  ],
]);

const redeemedMockCodePeers = new Map<string, OnlinePeerDto>();

function generateMockHex(len: number): string {
  const hex = '0123456789abcdef';
  return Array.from({ length: len }, () => hex[Math.floor(Math.random() * hex.length)]).join('');
}

function generateMockBase32(len: number): string {
  const alphabet = 'abcdefghijklmnopqrstuvwxyz234567';
  return Array.from({ length: len }, () =>
    alphabet[Math.floor(Math.random() * alphabet.length)],
  ).join('');
}

function findRoomOrDm(id: string): { record: MockRoomRecord; friend: FriendDto | null } | null {
  if (id.startsWith('dm-')) {
    const endpointId = id.slice(3);
    const friend = mockFriends.get(endpointId);
    const dm = mockDmRooms.get(id);
    if (!friend || !dm) return null;
    return { record: dm, friend };
  }
  const room = mockRooms.get(id);
  if (!room) return null;
  return { record: room, friend: null };
}

function toRoomDto(r: MockRoomRecord): RoomDto {
  return {
    id: r.id,
    id_text: r.id_text,
    name: r.name,
    member_limit: r.member_limit,
    unread_count: r.unread_count,
    online_count: r.online.length,
  };
}

function generateMockRoomIdText(): string {
  const alphabet = 'abcdefghijklmnopqrstuvwxyz234567';
  const chunk = () =>
    Array.from({ length: 6 }, () => alphabet[Math.floor(Math.random() * alphabet.length)]).join('');
  return `qbl-${chunk()}-${chunk()}-${chunk()}-${chunk()}`;
}

function normalizeRoomIdText(raw: string): string {
  return raw.trim().toLowerCase().replace(/\s+/g, '');
}

function emit<T>(eventName: string, payload: T): void {
  const set = listeners.get(eventName);
  if (!set) return;
  for (const fn of set) {
    fn(payload);
  }
}

function toShareDto(s: MockShareRecord): ShareDto {
  return {
    id: s.id,
    name: s.name,
    totalSize: s.totalSize,
    fileCount: s.fileCount,
    state: s.state,
    createdAt: s.createdAt,
    uploadedBytes: s.uploadedBytes,
    error: s.error,
    connType: s.connType,
  };
}

function toDownloadDto(d: MockDownloadRecord): DownloadDto {
  return {
    id: d.id,
    name: d.name,
    totalBytes: d.totalBytes,
    downloadedBytes: d.downloadedBytes,
    targetDir: d.targetDir,
    state: d.state,
    error: d.error,
    connType: d.connType,
    createdAt: d.createdAt,
    queuePos: d.state === 'Queued' ? (d.queuePos ?? null) : null,
  };
}

const mockPeers = new Map<string, PeerDto[]>([
  [
    'share-4k-archive',
    [
      {
        endpoint_id: '4f9a2c8e1b7d0e6a3c5f9b2d8a1e4c7f0b3d6a9c2e5f8b1d4a7c0e3f6b9a',
        nickname: 'Marina',
        conn_type: 'Direct',
        rtt_ms: 14,
        down_rate: 0,
        up_rate: Math.round(19.6 * MiB),
        progress: 0.74,
        state: 'Active',
      },
      {
        endpoint_id: '8c3e7a1d5b9f2c6e0a4d8b1f5c9e3a7d1b5f9c2e6a0d4b8f1c5e9a3d7b2c',
        nickname: 'Dmitry',
        conn_type: 'Relay',
        rtt_ms: 76,
        down_rate: 0,
        up_rate: Math.round(8.8 * MiB),
        progress: 0.31,
        state: 'Active',
      },
      {
        endpoint_id: '2b6d9f3a7c1e5b8d0f4a8c2e6b9d3f7a1c5e8b2d6f0a4c8e1b5d9f3a7c0e',
        nickname: null,
        conn_type: 'Mixed',
        rtt_ms: 42,
        down_rate: 0,
        up_rate: 0,
        progress: 0.08,
        state: 'Queued',
      },
    ],
  ],
  [
    'share-build-iso',
    [
      {
        endpoint_id: '7d1f5a9c3e7b2d6f0a4c8e1b5d9f3a7c1e5b9d2f6a0c4e8b1d5f9a3c7e2b',
        nickname: 'QA-Runner',
        conn_type: 'Direct',
        rtt_ms: 19,
        down_rate: 0,
        up_rate: Math.round(14.2 * MiB),
        progress: 0.46,
        state: 'Active',
      },
      {
        endpoint_id: '0c4e8b2d6f0a4c8e1b5d9f3a7c1e5b9d2f6a0c4e8b2d6f1a5c9e3b7d1f5a',
        nickname: null,
        conn_type: 'Relay',
        rtt_ms: 89,
        down_rate: 0,
        up_rate: Math.round(3.1 * MiB),
        progress: 0.15,
        state: 'Active',
      },
    ],
  ],
  [
    'dl-game-assets',
    [
      {
        endpoint_id: '9e1b5d7f3a8c2e6b0d4f9a1c5e8b3d7f2a6c0e4b8d1f5a9c3e7b2d6f0a4c',
        nickname: 'Studio-NAS',
        conn_type: 'Direct',
        rtt_ms: 11,
        down_rate: Math.round(41.5 * MiB),
        up_rate: Math.round(4.2 * MiB),
        progress: 1,
        state: 'Active',
      },
      {
        endpoint_id: '6a0c4e8b2d5f9a3c7e1b6d0f4a8c2e5b9d3f7a1c6e0b4d8f2a5c9e3b7d1f',
        nickname: 'Elena',
        conn_type: 'Mixed',
        rtt_ms: 34,
        down_rate: Math.round(12.7 * MiB),
        up_rate: Math.round(3.9 * MiB),
        progress: 0.68,
        state: 'Active',
      },
      {
        endpoint_id: '1d5f9a3c7e2b6d0f4a8c1e5b9d3f7a2c6e0b4d8f1a5c9e3b7d2f6a0c4e8b',
        nickname: null,
        conn_type: 'Relay',
        rtt_ms: 118,
        down_rate: 0,
        up_rate: 0,
        progress: 0.45,
        state: 'Idle',
      },
    ],
  ],
  [
    'dl-podcast-master',
    [
      {
        endpoint_id: '5c8e2a6d0b4f8c1e5a9d3b7f0c4e8a2d6b9f3c7e1a5d9b2f6c0e4a8d2b5f',
        nickname: 'Igor',
        conn_type: 'Relay',
        rtt_ms: 68,
        down_rate: Math.round(6.8 * MiB),
        up_rate: 0,
        progress: 1,
        state: 'Active',
      },
    ],
  ],
  [
    'dl-queued-backup',
    [
      {
        endpoint_id: '3a7c1e5b9d2f6a0c4e8b1d5f9a3c7e0b4d8f2a6c9e3b7d1f5a0c4e8b2d6f',
        nickname: 'Render-Node-01',
        conn_type: 'Relay',
        rtt_ms: 54,
        down_rate: 0,
        up_rate: 0,
        progress: 1,
        state: 'Queued',
      },
    ],
  ],
]);

function getPeersSnapshot(id: string): PeerDto[] {
  const share = shares.get(id);
  if (share) {
    if (share.state !== 'Active') return [];
    const list = mockPeers.get(id);
    if (!list) return [];
    return list.map((p) => ({ ...p }));
  }

  const dl = downloads.get(id);
  if (dl) {
    if (dl.state === 'Paused' || dl.state === 'Completed' || dl.state === 'Error') return [];
    const list = mockPeers.get(id);
    if (!list) return [];
    return list.map((p) => ({ ...p }));
  }

  return [];
}

function tickMockPeers(id: string): void {
  const list = mockPeers.get(id);
  if (list && list.length > 0) {
    const share = shares.get(id);
    const dl = downloads.get(id);
    const isActiveTransfer =
      (share && share.state === 'Active') ||
      (dl && (dl.state === 'Downloading' || dl.state === 'Connecting'));

    if (isActiveTransfer) {
      for (const peer of list) {
        if (peer.rtt_ms !== null) {
          const delta = Math.round((Math.random() - 0.5) * 6);
          peer.rtt_ms = Math.max(4, peer.rtt_ms + delta);
        }
        if (peer.state === 'Active') {
          const jitter = 0.88 + Math.random() * 0.24;
          if (peer.up_rate > 0) {
            peer.up_rate = Math.max(128 * 1024, Math.round(peer.up_rate * jitter));
          }
          if (peer.down_rate > 0) {
            peer.down_rate = Math.max(128 * 1024, Math.round(peer.down_rate * jitter));
          }
          if (share && peer.progress !== null && peer.progress < 1) {
            peer.progress = Math.min(1, Number((peer.progress + 0.008).toFixed(3)));
          }
        }
      }
    }
  }

  emit<PeersUpdateEvent>('peers://update', {
    id,
    peers: getPeersSnapshot(id),
  });
}

function tickMockProgress(): void {
  const batch: TransferProgressItem[] = [];
  const stateChanges: TransferStateEvent[] = [];

  for (const share of shares.values()) {
    if (share.state === 'Preparing') {
      const step = Math.max(Math.round(share.totalSize * 0.28), 32 * MiB);
      share.preparingDone = Math.min(share.totalSize, share.preparingDone + step);
      if (share.preparingDone >= share.totalSize) {
        share.state = 'Active';
        share.upRate = 0;
        stateChanges.push({ id: share.id, state: 'Active' });
      }
      batch.push({
        id: share.id,
        kind: 'share',
        state: share.state,
        done: share.preparingDone,
        total: share.totalSize,
        down_rate: 0,
        up_rate: share.upRate,
        eta_s: null,
        peers: share.peers,
      });
    } else if (share.state === 'Active') {
      const jitter = 0.85 + Math.random() * 0.3;
      const baseRate = share.peers > 0 ? Math.round(24 * MiB * jitter) : 0;
      share.upRate = baseRate;
      share.uploadedBytes += Math.round(baseRate * 0.5);
      batch.push({
        id: share.id,
        kind: 'share',
        state: share.state,
        done: share.totalSize,
        total: share.totalSize,
        down_rate: 0,
        up_rate: share.upRate,
        eta_s: null,
        peers: share.peers,
      });
    }
  }

  for (const dl of downloads.values()) {
    if (dl.state === 'Connecting') {
      dl.state = 'Downloading';
      dl.peers = 1;
      dl.downRate = Math.round(38 * MiB);
      stateChanges.push({ id: dl.id, state: 'Downloading' });
    }

    if (dl.state === 'Downloading') {
      const jitter = 0.88 + Math.random() * 0.24;
      const base = dl.connType === 'Relay' ? 6.5 * MiB : 52 * MiB;
      const rate = Math.round(base * jitter);
      dl.downRate = rate;
      dl.upRate = dl.connType === 'Direct' ? Math.round(rate * 0.14) : 0;
      dl.downloadedBytes = Math.min(dl.totalBytes, dl.downloadedBytes + Math.round(rate * 0.5));

      const remaining = Math.max(0, dl.totalBytes - dl.downloadedBytes);
      const eta = rate > 0 ? Math.ceil(remaining / rate) : null;

      if (dl.downloadedBytes >= dl.totalBytes) {
        dl.state = 'Verifying';
        dl.downRate = 0;
        dl.upRate = 0;
        stateChanges.push({ id: dl.id, state: 'Verifying' });
      }

      batch.push({
        id: dl.id,
        kind: 'download',
        state: dl.state,
        done: dl.downloadedBytes,
        total: dl.totalBytes,
        down_rate: dl.downRate,
        up_rate: dl.upRate,
        eta_s: dl.state === 'Downloading' ? eta : null,
        peers: dl.peers,
      });
    } else if (dl.state === 'Verifying') {
      dl.state = 'Completed';
      dl.downRate = 0;
      dl.upRate = 0;
      dl.peers = 0;
      stateChanges.push({ id: dl.id, state: 'Completed' });
      batch.push({
        id: dl.id,
        kind: 'download',
        state: 'Completed',
        done: dl.totalBytes,
        total: dl.totalBytes,
        down_rate: 0,
        up_rate: 0,
        eta_s: 0,
        peers: 0,
      });
    }
  }

  for (const ev of stateChanges) {
    emit('transfer://state', ev);
  }
  if (batch.length > 0) {
    emit('transfer://progress', batch);
  }

  tickCount += 1;
  if (tickCount % 2 === 0 && watchedPeersId !== null) {
    tickMockPeers(watchedPeersId);
  }
}

function hasAnyListeners(): boolean {
  for (const set of listeners.values()) {
    if (set.size > 0) return true;
  }
  return false;
}

function ensureTicker(): void {
  if (tickHandle !== null) return;
  tickHandle = setInterval(tickMockProgress, 500);
}

function stopTickerIfIdle(): void {
  if (!hasAnyListeners() && tickHandle !== null) {
    clearInterval(tickHandle);
    tickHandle = null;
  }
}

let cachedBigInvitePreview: MockInviteFiles | null = null;

function getBigMockInvitePreview(): MockInviteFiles {
  if (cachedBigInvitePreview) {
    return cachedBigInvitePreview;
  }

  const batches = 12;
  const subdirs = ['frames', 'masks', 'meta', 'proxies', 'thumbs'] as const;
  const filesPerSubdir = 200;
  const files: InvitePreviewDto['files'] = [
    { path: 'README.md', size: 6_144 },
    { path: 'manifest.json', size: 1_245_184 },
  ];
  let totalSize = 6_144 + 1_245_184;

  for (let b = 1; b <= batches; b += 1) {
    const batchDir = `batch_${String(b).padStart(2, '0')}`;
    for (let s = 0; s < subdirs.length; s += 1) {
      const sub = subdirs[s];
      const ext = sub === 'meta' ? 'json' : sub === 'thumbs' ? 'jpg' : 'png';
      const baseSize = sub === 'meta' ? 4_096 : sub === 'thumbs' ? 32_768 : 262_144;
      for (let f = 1; f <= filesPerSubdir; f += 1) {
        const size = baseSize + ((b * 97 + s * 31 + f * 17) % 65_536);
        totalSize += size;
        files.push({
          path: `${batchDir}/${sub}/item_${String(f).padStart(4, '0')}.${ext}`,
          size,
        });
      }
    }
  }

  cachedBigInvitePreview = {
    name: 'Dataset_12k_Frames',
    size: totalSize,
    files,
  };
  return cachedBigInvitePreview;
}

/** Fills the fields that follow from the list: the mock sender normally answers in time. */
function parseMockInvite(raw: string): InvitePreviewDto {
  if (/mock:nolist$/i.test(raw.trim())) {
    return {
      name: 'Huge_Folder',
      size: 216 * GiB,
      file_count: 104_000,
      files: [],
      files_known: false,
      list_rejected: false,
    };
  }
  const [line, list] = raw.trim().split(/\s*\n\s*/);
  const preview = parseMockInviteFiles(line);
  const file_count = preview.files.length;
  if (list === 'qbl-list1:bad') {
    return { ...preview, file_count, files: [], files_known: false, list_rejected: true };
  }
  return { ...preview, file_count, files_known: true, list_rejected: false };
}

type MockInviteFiles = Pick<InvitePreviewDto, 'name' | 'size' | 'files'>;

function parseMockInviteFiles(raw: string): MockInviteFiles {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw makeError('InvalidInvite', 'Invite text is empty');
  }
  if (trimmed.toLowerCase().includes('diskfull')) {
    return {
      name: 'Huge_Dataset_2TB.tar',
      size: 2048 * GiB,
      files: [{ path: 'Huge_Dataset_2TB.tar', size: 2048 * GiB }],
    };
  }
  const normalized = trimmed.replace(/^qbl:\/\/invite\//i, '');
  const normalizedLower = normalized.toLowerCase();
  if (normalizedLower === 'qbl-mock-big' || normalizedLower === 'mock:big') {
    return getBigMockInvitePreview();
  }
  const looksValid =
    normalized.startsWith('qbl1') ||
    normalizedLower.endsWith('.qbl') ||
    normalized.startsWith('mock:');

  if (!looksValid || normalized.length < 10) {
    throw makeError('InvalidInvite', 'Expected qbl1... invite or qbl://invite/... URI');
  }

  // Match an existing mock share invite if pasted back
  for (const share of shares.values()) {
    if (share.inviteText === normalized) {
      return {
        name: share.name,
        size: share.totalSize,
        files:
          share.fileCount === 1
            ? [{ path: share.name, size: share.totalSize }]
            : [
                { path: 'README.md', size: 12_480 },
                { path: 'clips/A001_C004_4K.mov', size: Math.round(share.totalSize * 0.45) },
                { path: 'clips/A002_C011_4K.mov', size: Math.round(share.totalSize * 0.35) },
                { path: 'luts/Rec709_Film.cube', size: 245_760 },
                {
                  path: 'audio/Dialogue_Stem.wav',
                  size: Math.max(1024, share.totalSize - Math.round(share.totalSize * 0.8) - 258_240),
                },
              ],
      };
    }
  }

  return {
    name: 'Project_Delivery_2026',
    size: Math.round(3.45 * GiB),
    files: [
      { path: 'README.txt', size: 8_192 },
      { path: 'renders/Final_Cut_4K.mp4', size: Math.round(2.1 * GiB) },
      { path: 'renders/Preview_1080p.mp4', size: Math.round(420 * MiB) },
      { path: 'assets/textures/Wood_4K.exr', size: Math.round(512 * MiB) },
      { path: 'assets/textures/Concrete_4K.exr', size: Math.round(448 * MiB) },
      { path: 'assets/Scene_Main.blend', size: Math.round(14 * MiB) },
    ],
  };
}

export async function mockListen<T>(
  eventName: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  let set = listeners.get(eventName);
  if (!set) {
    set = new Set();
    listeners.set(eventName, set);
  }
  const wrapped = handler as Listener;
  set.add(wrapped);
  ensureTicker();

  return () => {
    set?.delete(wrapped);
    stopTickerIfIdle();
  };
}

export async function mockInvoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  // Small delay to make loading states visible and realistic
  await new Promise((resolve) => setTimeout(resolve, 60));

  switch (cmd) {
    case 'share_list':
      return Array.from(shares.values()).map(toShareDto) as T;

    case 'share_create': {
      const path = String(args.path ?? '');
      if (!path) {
        throw makeError('Io', 'No file or folder path selected');
      }
      const id = `share-mock-${++idSeq}`;
      const name = basename(path);
      const isFolder = !name.includes('.');
      const totalSize = isFolder ? Math.round(2.8 * GiB) : Math.round(1.4 * GiB);
      const record: MockShareRecord = {
        id,
        name,
        totalSize,
        fileCount: isFolder ? 12 : 1,
        state: 'Preparing',
        createdAt: nowMs(),
        uploadedBytes: 0,
        connType: 'Direct',
        preparingDone: 0,
        upRate: 0,
        peers: 0,
        inviteText: `qbl1${id.replace(/[^a-z0-9]/gi, '')}x7k4m2p9v8n2q5w1r6y0t4b8c3f`,
      };
      shares.set(id, record);
      return toShareDto(record) as T;
    }

    case 'share_cancel_create':
      return false as T;

    case 'share_pause': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      share.state = 'Paused';
      share.upRate = 0;
      emit<TransferStateEvent>('transfer://state', { id: share.id, state: 'Paused' });
      return undefined as T;
    }

    case 'share_resume': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      share.state = 'Active';
      emit<TransferStateEvent>('transfer://state', { id: share.id, state: 'Active' });
      return undefined as T;
    }

    case 'share_stop': {
      const id = String(args.id ?? '');
      const share = shares.get(id);
      if (!share) throw makeError('NotFound', 'Share not found');
      share.state = 'Stopped';
      share.upRate = 0;
      shares.delete(id);
      mockPeers.delete(id);
      if (watchedPeersId === id) {
        watchedPeersId = null;
      }
      emit<TransferStateEvent>('transfer://state', { id, state: 'Stopped' });
      return undefined as T;
    }

    case 'share_invite': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      return { text: share.inviteText } as T;
    }

    case 'share_save_invite': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      return undefined as T;
    }

    case 'invite_read_file':
      return { text: 'qbl1mockinvite12345\nqbl-list1:AAAA\n' } as T;

    case 'invite_inspect': {
      const preview = parseMockInvite(String(args.text ?? ''));
      return preview as T;
    }

    case 'download_list':
      return Array.from(downloads.values()).map(toDownloadDto) as T;

    case 'download_start': {
      const text = String(args.text ?? '');
      if (text.toLowerCase().includes('diskfull')) {
        throw makeError('DiskFull', 'Not enough free disk space on target drive');
      }
      const preview = parseMockInvite(text);
      const selected = Array.isArray(args.selected) ? (args.selected as number[]) : undefined;
      const totalBytes = selected
        ? selected.reduce((acc, idx) => acc + (preview.files[idx]?.size ?? 0), 0)
        : preview.size;

      const id = `dl-mock-${++idSeq}`;
      const record: MockDownloadRecord = {
        id,
        name: preview.name,
        totalBytes: Math.max(totalBytes, 1024),
        downloadedBytes: 0,
        targetDir: String(args.targetDir || mockSettings.download_dir),
        state: 'Connecting',
        connType: 'Direct',
        createdAt: nowMs(),
        downRate: 0,
        upRate: 0,
        peers: 0,
      };
      downloads.set(id, record);
      return toDownloadDto(record) as T;
    }

    case 'download_pause': {
      const dl = downloads.get(String(args.id ?? ''));
      if (!dl) throw makeError('NotFound', 'Download not found');
      dl.state = 'Paused';
      dl.downRate = 0;
      dl.upRate = 0;
      emit<TransferStateEvent>('transfer://state', { id: dl.id, state: 'Paused' });
      return undefined as T;
    }

    case 'download_resume': {
      const dl = downloads.get(String(args.id ?? ''));
      if (!dl) throw makeError('NotFound', 'Download not found');
      dl.state = 'Downloading';
      dl.error = null;
      dl.queuePos = null;
      emit<TransferStateEvent>('transfer://state', { id: dl.id, state: 'Downloading' });
      return undefined as T;
    }

    case 'download_remove': {
      const id = String(args.id ?? '');
      if (!downloads.has(id)) throw makeError('NotFound', 'Download not found');
      downloads.delete(id);
      return undefined as T;
    }

    case 'download_open_folder': {
      const dl = downloads.get(String(args.id ?? ''));
      if (!dl) throw makeError('NotFound', 'Download not found');
      return undefined as T;
    }

    case 'peers_of': {
      const id = String(args.id ?? '');
      return getPeersSnapshot(id) as T;
    }

    case 'peers_watch': {
      const rawId = args.id;
      watchedPeersId = typeof rawId === 'string' && rawId.length > 0 ? rawId : null;
      return undefined as T;
    }

    case 'room_list':
      return Array.from(mockRooms.values()).map(toRoomDto) as T;

    case 'room_create': {
      const name = String(args.name ?? '').trim();
      if (name.length < 1 || name.length > 64) {
        throw makeError('Internal', 'Room name must be 1–64 characters');
      }
      const rawLimit = args.memberLimit ?? args.member_limit;
      const memberLimit =
        typeof rawLimit === 'number' && Number.isFinite(rawLimit) ? Math.round(rawLimit) : 20;
      if (memberLimit < 2 || memberLimit > 50) {
        throw makeError('Internal', 'Member limit must be between 2 and 50');
      }

      const id = `room-mock-${++idSeq}`;
      const idText = generateMockRoomIdText();
      const now = nowSec();
      const me: OnlinePeerDto = {
        endpoint_id: mockIdentity.endpoint_id,
        nickname: mockIdentity.nickname,
      };
      const metaEv: RoomEventDto = {
        id: makeEventId(id, 1),
        room: id,
        author: me.endpoint_id,
        author_nickname: me.nickname,
        lamport: 1,
        wall_time: now,
        mine: true,
        body: { type: 'Meta', name, member_limit: memberLimit },
        dm: null,
        delivered: null,
      };
      const joinEv: RoomEventDto = {
        id: makeEventId(id, 2),
        room: id,
        author: me.endpoint_id,
        author_nickname: me.nickname,
        lamport: 2,
        wall_time: now,
        mine: true,
        body: { type: 'Join', nickname: me.nickname },
        dm: null,
        delivered: null,
      };
      const record: MockRoomRecord = {
        id,
        id_text: idText,
        name,
        member_limit: memberLimit,
        unread_count: 0,
        online: [me],
        events: [metaEv, joinEv],
        files: [],
        nextLamport: 3,
      };
      mockRooms.set(id, record);
      return toRoomDto(record) as T;
    }

    case 'room_join': {
      const rawIdText = String(args.idText ?? args.id_text ?? '');
      const normalized = normalizeRoomIdText(rawIdText);
      if (!normalized) {
        throw makeError('RoomNotFound', 'Room ID is empty');
      }
      if (normalized.startsWith('qblf1')) {
        throw makeError('FriendCodeInRoomField', 'A friend code was entered as a room ID');
      }
      if (normalized === 'qbl-full') {
        throw makeError('RoomFull', 'Room has reached its member limit');
      }

      const compactInput = normalized.replace(/-/g, '');
      for (const room of mockRooms.values()) {
        const compactRoom = normalizeRoomIdText(room.id_text).replace(/-/g, '');
        if (compactRoom === compactInput) {
          return toRoomDto(room) as T;
        }
      }

      if (normalized === 'qbl-demo' || compactInput === 'qbldemo01room02abcdef') {
        const id = `room-joined-${++idSeq}`;
        const now = nowSec();
        const me: OnlinePeerDto = {
          endpoint_id: mockIdentity.endpoint_id,
          nickname: mockIdentity.nickname,
        };
        const record: MockRoomRecord = {
          id,
          id_text: normalized.startsWith('qbl-') ? normalized : 'qbl-demo01-room02-abcdef',
          name: 'Демо-комната друзей',
          member_limit: 20,
          unread_count: 0,
          online: [me, PEER_ELENA],
          events: [
            {
              id: makeEventId(id, 1),
              room: id,
              author: PEER_ELENA.endpoint_id,
              author_nickname: PEER_ELENA.nickname,
              lamport: 1,
              wall_time: now - 600,
              mine: false,
              body: { type: 'Meta', name: 'Демо-комната друзей', member_limit: 20 },
              dm: null,
              delivered: null,
            },
            {
              id: makeEventId(id, 2),
              room: id,
              author: PEER_ELENA.endpoint_id,
              author_nickname: PEER_ELENA.nickname,
              lamport: 2,
              wall_time: now - 300,
              mine: false,
              body: { type: 'Chat', text: 'Добро пожаловать! Закидывайте файлы прямо сюда.' },
              dm: null,
              delivered: null,
            },
            {
              id: makeEventId(id, 3),
              room: id,
              author: me.endpoint_id,
              author_nickname: me.nickname,
              lamport: 3,
              wall_time: now,
              mine: true,
              body: { type: 'Join', nickname: me.nickname },
              dm: null,
              delivered: null,
            },
          ],
          files: [],
          nextLamport: 4,
        };
        mockRooms.set(id, record);
        return toRoomDto(record) as T;
      }

      throw makeError('RoomNotFound', 'Room not found or no members online');
    }

    case 'room_leave': {
      const id = String(args.id ?? '');
      if (id.startsWith('dm-')) {
        throw makeError('Internal', 'use friend_remove');
      }
      if (!mockRooms.has(id)) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      mockRooms.delete(id);
      return undefined as T;
    }

    case 'room_messages': {
      const id = String(args.id ?? '');
      const target = findRoomOrDm(id);
      if (!target) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      const { record: room } = target;
      const limit = Math.max(1, Math.min(200, Number(args.limit ?? 30)));
      const before = typeof args.before === 'string' && args.before ? args.before : undefined;

      let endIdx = room.events.length;
      if (before) {
        const foundIdx = room.events.findIndex((e) => e.id === before);
        endIdx = foundIdx === -1 ? 0 : foundIdx;
      }
      const startIdx = Math.max(0, endIdx - limit);
      return room.events.slice(startIdx, endIdx).map((e) => ({ ...e })) as T;
    }

    case 'room_send': {
      const id = String(args.id ?? '');
      const target = findRoomOrDm(id);
      if (!target) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      const { record: room, friend } = target;
      if (friend?.removed_by_peer) {
        throw makeError('FriendRemoved', 'The user removed you from friends');
      }
      const text = String(args.text ?? '');
      if (text.trim().length === 0 || text.length > 4000) {
        throw makeError('Internal', 'Message text must be 1–4000 characters');
      }
      const seq = room.nextLamport++;
      const ev: RoomEventDto = {
        id: makeEventId(id, seq),
        room: id,
        author: mockIdentity.endpoint_id,
        author_nickname: mockIdentity.nickname,
        lamport: seq,
        wall_time: nowSec(),
        mine: true,
        body: { type: 'Chat', text },
        dm: friend ? friend.endpoint_id : null,
        delivered: friend ? friend.online : null,
      };
      room.events.push(ev);
      emit<RoomEventDto>('room://event', { ...ev });
      return { ...ev } as T;
    }

    case 'room_share_file': {
      const id = String(args.id ?? '');
      const target = findRoomOrDm(id);
      if (!target) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      const { record: room, friend } = target;
      if (friend?.removed_by_peer) {
        throw makeError('FriendRemoved', 'The user removed you from friends');
      }
      const path = String(args.path ?? '');
      if (!path) {
        throw makeError('Io', 'No file or folder path selected');
      }
      const name = basename(path);
      const isFolder = !name.includes('.');
      const size = isFolder ? Math.round(185 * MiB) : Math.round(64 * MiB);
      const fileCount = isFolder ? 9 : 1;
      const rootHash = `b3-room-${++idSeq}-${Date.now().toString(36)}`;
      const seq = room.nextLamport++;
      const wallTime = nowSec();
      const ev: RoomEventDto = {
        id: makeEventId(id, seq),
        room: id,
        author: mockIdentity.endpoint_id,
        author_nickname: mockIdentity.nickname,
        lamport: seq,
        wall_time: wallTime,
        mine: true,
        body: {
          type: 'FileShared',
          root_hash: rootHash,
          name,
          size,
          file_count: fileCount,
        },
        dm: friend ? friend.endpoint_id : null,
        delivered: friend ? friend.online : null,
      };
      room.events.push(ev);
      room.files.unshift({
        root_hash: rootHash,
        name,
        size,
        file_count: fileCount,
        author: mockIdentity.endpoint_id,
        author_nickname: mockIdentity.nickname,
        wall_time: wallTime,
        mine: true,
        download_id: null,
      });
      emit<RoomEventDto>('room://event', { ...ev });
      return { ...ev } as T;
    }

    case 'room_download_file': {
      const id = String(args.id ?? '');
      const target = findRoomOrDm(id);
      if (!target) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      const { record: room, friend } = target;
      const rootHash = String(args.rootHash ?? args.root_hash ?? '');
      const file = room.files.find((f) => f.root_hash === rootHash);
      if (!file) {
        throw makeError('NotFound', 'File not found in room');
      }
      if (file.download_id) {
        const existing = downloads.get(file.download_id);
        if (existing) {
          return toDownloadDto(existing) as T;
        }
      }
      const dlId = `dl-room-${++idSeq}`;
      const peerOffline = friend !== null && !friend.online;
      const record: MockDownloadRecord = {
        id: dlId,
        name: file.name,
        totalBytes: Math.max(file.size, 1024),
        downloadedBytes: 0,
        targetDir: String(args.targetDir ?? args.target_dir ?? mockSettings.download_dir),
        state: peerOffline ? 'WaitingForPeers' : 'Connecting',
        connType: peerOffline ? 'None' : 'Direct',
        createdAt: nowMs(),
        downRate: 0,
        upRate: 0,
        peers: peerOffline ? 0 : 1,
      };
      downloads.set(dlId, record);
      file.download_id = dlId;
      return toDownloadDto(record) as T;
    }

    case 'room_remove_file': {
      const id = String(args.id ?? '');
      const target = findRoomOrDm(id);
      if (!target) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      const { record: room, friend } = target;
      if (friend?.removed_by_peer) {
        throw makeError('FriendRemoved', 'The user removed you from friends');
      }
      const rootHash = String(args.rootHash ?? args.root_hash ?? '');
      const idx = room.files.findIndex((f) => f.root_hash === rootHash);
      if (idx === -1) {
        throw makeError('NotFound', 'File not found in room');
      }
      if (!room.files[idx].mine) {
        throw makeError('Internal', 'Only the author can remove a shared file');
      }
      room.files.splice(idx, 1);
      const seq = room.nextLamport++;
      const ev: RoomEventDto = {
        id: makeEventId(id, seq),
        room: id,
        author: mockIdentity.endpoint_id,
        author_nickname: mockIdentity.nickname,
        lamport: seq,
        wall_time: nowSec(),
        mine: true,
        body: { type: 'FileRemoved', root_hash: rootHash },
        dm: friend ? friend.endpoint_id : null,
        delivered: friend ? friend.online : null,
      };
      room.events.push(ev);
      emit<RoomEventDto>('room://event', { ...ev });
      return { ...ev } as T;
    }

    case 'room_files': {
      const id = String(args.id ?? '');
      const target = findRoomOrDm(id);
      if (!target) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      return [...target.record.files]
        .sort((a, b) => b.wall_time - a.wall_time)
        .map((f) => ({ ...f })) as T;
    }

    case 'room_presence': {
      const id = String(args.id ?? '');
      const target = findRoomOrDm(id);
      if (!target) {
        throw makeError('RoomNotFound', 'Room not found');
      }
      if (target.friend) {
        const me: OnlinePeerDto = {
          endpoint_id: mockIdentity.endpoint_id,
          nickname: mockIdentity.nickname,
        };
        if (!target.friend.online) {
          return [me] as T;
        }
        return [
          me,
          { endpoint_id: target.friend.endpoint_id, nickname: target.friend.nickname },
        ] as T;
      }
      return target.record.online.map((p) => ({ ...p })) as T;
    }

    case 'room_mark_read': {
      const id = String(args.id ?? '');
      if (id.startsWith('dm-')) {
        const friend = mockFriends.get(id.slice(3));
        const dm = mockDmRooms.get(id);
        if (dm) {
          dm.unread_count = 0;
        }
        if (friend && friend.unread_count > 0) {
          friend.unread_count = 0;
          emit<FriendDto>('friend://update', { ...friend });
        }
        return undefined as T;
      }
      const room = mockRooms.get(id);
      if (room) {
        room.unread_count = 0;
      }
      return undefined as T;
    }

    case 'friend_code_create': {
      const token = generateMockHex(32);
      const createdAt = nowSec();
      const code: FriendCodeDto = {
        token,
        text: `qblf1${generateMockBase32(58)}`,
        created_at: createdAt,
        expires_at: createdAt + 7 * 86_400,
      };
      mockFriendCodes.set(token, code);
      return { ...code } as T;
    }

    case 'friend_code_list':
      return Array.from(mockFriendCodes.values()).map((c) => ({ ...c })) as T;

    case 'friend_code_revoke': {
      const token = String(args.token ?? '');
      mockFriendCodes.delete(token);
      return undefined as T;
    }

    case 'friend_add': {
      const rawCode = String(args.code ?? '').trim();
      const lower = rawCode.toLowerCase();
      const compact = lower.replace(/\s+/g, '');

      if (!compact) {
        throw makeError('FriendCodeInvalid', 'Invalid friend code');
      }
      if (compact.startsWith('qbl-')) {
        throw makeError('RoomIdInFriendField', 'A room ID was entered as a friend code');
      }
      if (compact.startsWith('qbl1') || lower.startsWith('qbl://')) {
        throw makeError('InviteInFriendField', 'An invite was entered as a friend code');
      }
      if (!compact.startsWith('qblf1')) {
        throw makeError('FriendCodeInvalid', 'Invalid friend code');
      }

      let peer = redeemedMockCodePeers.get(compact);
      if (!peer) {
        if (!mockFriends.has(PEER_ELENA.endpoint_id)) {
          peer = PEER_ELENA;
        } else if (!mockFriends.has(PEER_DMITRY.endpoint_id)) {
          peer = PEER_DMITRY;
        } else {
          peer = {
            endpoint_id: generateMockHex(64),
            nickname: `Friend ${++idSeq}`,
          };
        }
        redeemedMockCodePeers.set(compact, peer);
      }

      const now = nowSec();
      const dmId = makeDmId(peer.endpoint_id);
      const existingFriend = mockFriends.get(peer.endpoint_id);
      const friend: FriendDto = existingFriend
        ? {
            ...existingFriend,
            nickname: peer.nickname,
            removed_by_peer: false,
            online: true,
          }
        : {
            endpoint_id: peer.endpoint_id,
            short_id: peer.endpoint_id.slice(0, 6),
            nickname: peer.nickname,
            alias: null,
            online: true,
            unread_count: 0,
            removed_by_peer: false,
            added_at: now,
            dm_id: dmId,
          };

      mockFriends.set(friend.endpoint_id, friend);

      if (!mockDmRooms.has(dmId)) {
        const me: OnlinePeerDto = {
          endpoint_id: mockIdentity.endpoint_id,
          nickname: mockIdentity.nickname,
        };
        mockDmRooms.set(dmId, {
          id: dmId,
          id_text: '',
          name: friend.nickname,
          member_limit: 2,
          unread_count: 0,
          online: [me, peer],
          events: [
            {
              id: makeEventId(dmId, 1),
              room: dmId,
              author: peer.endpoint_id,
              author_nickname: peer.nickname,
              lamport: 1,
              wall_time: now - 5,
              mine: false,
              body: { type: 'Join', nickname: peer.nickname },
              dm: friend.endpoint_id,
              delivered: null,
            },
            {
              id: makeEventId(dmId, 2),
              room: dmId,
              author: me.endpoint_id,
              author_nickname: me.nickname,
              lamport: 2,
              wall_time: now,
              mine: true,
              body: { type: 'Join', nickname: me.nickname },
              dm: friend.endpoint_id,
              delivered: true,
            },
          ],
          files: [],
          nextLamport: 3,
        });
      }

      emit<FriendDto>('friend://update', { ...friend });
      const result: FriendAddResult = { status: 'added', friend: { ...friend } };
      return result as T;
    }

    case 'friend_pending':
      return Array.from(mockFriendPending.values()).map((p) => ({ ...p })) as T;

    case 'friend_pending_cancel': {
      const creator = String(args.creator ?? '');
      mockFriendPending.delete(creator);
      emit<FriendRedeemDto[]>(
        'friend://pending',
        Array.from(mockFriendPending.values()).map((p) => ({ ...p })),
      );
      return undefined as T;
    }

    case 'friend_list':
      return Array.from(mockFriends.values()).map((f) => ({ ...f })) as T;

    case 'friend_rename': {
      const endpointId = String(args.endpoint_id ?? args.endpointId ?? '');
      const friend = mockFriends.get(endpointId);
      if (!friend) {
        throw makeError('NotFound', 'Friend not found');
      }
      const rawAlias = args.alias;
      const trimmed = typeof rawAlias === 'string' ? rawAlias.trim() : '';
      if (Array.from(trimmed).length > 64) {
        throw makeError('Internal', 'Alias must be at most 64 characters');
      }
      friend.alias = trimmed.length > 0 ? trimmed : null;
      emit<FriendDto>('friend://update', { ...friend });
      return { ...friend } as T;
    }

    case 'friend_remove': {
      const endpointId = String(args.endpoint_id ?? args.endpointId ?? '');
      const friend = mockFriends.get(endpointId);
      if (!friend) {
        throw makeError('NotFound', 'Friend not found');
      }
      mockFriends.delete(endpointId);
      mockDmRooms.delete(friend.dm_id);
      emit<FriendRemovedEvent>('friend://removed', { endpoint_id: endpointId });
      return undefined as T;
    }

    case 'settings_get':
      return { ...mockSettings } as T;

    case 'settings_set': {
      const next = (args.settings ?? args) as Partial<Settings>;
      const candidate: Settings = { ...mockSettings, ...next };
      if (candidate.relay_url !== null) {
        let validRelay = false;
        try {
          const parsed = new URL(candidate.relay_url);
          validRelay =
            (parsed.protocol === 'http:' || parsed.protocol === 'https:') &&
            parsed.hostname.length > 0 &&
            !/\s/.test(candidate.relay_url);
        } catch {
          validRelay = false;
        }
        if (!validRelay) {
          throw makeError('Internal', 'invalid settings: relay_url must be an http(s) URL');
        }
      }
      if (
        !Number.isInteger(candidate.max_peers_per_share) ||
        candidate.max_peers_per_share < 1 ||
        candidate.max_peers_per_share > 64
      ) {
        throw makeError('Internal', 'invalid settings: max_peers_per_share must be 1..=64');
      }
      if (
        !Number.isInteger(candidate.max_connections_total) ||
        candidate.max_connections_total < 1 ||
        candidate.max_connections_total > 1000
      ) {
        throw makeError('Internal', 'invalid settings: max_connections_total must be 1..=1000');
      }
      if (
        !Number.isInteger(candidate.idle_disconnect_min) ||
        candidate.idle_disconnect_min < 1 ||
        candidate.idle_disconnect_min > 120
      ) {
        throw makeError('Internal', 'invalid settings: idle_disconnect_min must be 1..=120');
      }
      if (
        !Number.isInteger(candidate.download_limit_kbps) ||
        candidate.download_limit_kbps < 0
      ) {
        throw makeError('Internal', 'invalid settings: download_limit_kbps must be >= 0');
      }
      if (!Number.isInteger(candidate.upload_limit_kbps) || candidate.upload_limit_kbps < 0) {
        throw makeError('Internal', 'invalid settings: upload_limit_kbps must be >= 0');
      }
      mockSettings = candidate;
      return { ...mockSettings } as T;
    }

    case 'identity_get':
      return { ...mockIdentity } as T;

    case 'identity_set_nickname': {
      const trimmed = String(args.nickname ?? '').trim();
      const charCount = Array.from(trimmed).length;
      if (charCount < 1 || charCount > 32 || /[\u0000-\u001F\u007F-\u009F]/.test(trimmed)) {
        throw makeError(
          'Internal',
          'invalid nickname: expected 1..=32 printable characters',
        );
      }
      mockIdentity = { ...mockIdentity, nickname: trimmed };
      return { ...mockIdentity } as T;
    }

    case 'net_status':
      return { ...mockNetStatus } as T;

    case 'app_pending_invite':
      return null as T;

    case 'update_check':
      return null as T;

    case 'update_install':
      return undefined as T;

    case 'app_restart_required':
      return (mockSettings.relay_url !== bootRelayUrl || mockSettings.use_dht !== bootUseDht) as T;

    case 'app_restart': {
      bootRelayUrl = mockSettings.relay_url;
      bootUseDht = mockSettings.use_dht;
      return undefined as T;
    }

    default:
      throw makeError('Internal', `Mock command not implemented: ${cmd}`);
  }
}
