import { DurableObject } from 'cloudflare:workers';
import type {
  Role,
  SignalingClientMessage,
  SignalingServerMessage,
  StreamConfig,
} from '@remote-honey/protocol';

interface Env {
  SIGNALING_ROOM: DurableObjectNamespace<SignalingRoom>;
  CF_TURN_KEY_ID?: string;
  CF_TURN_API_TOKEN?: string;
}

interface RoomStateMeta {
  passwordHash: string;
  config: StreamConfig;
  failedAttempts: number;
  lockedUntilMs: number;
}

interface SocketAttachment {
  role: Role | 'unauthenticated';
  roomId: string;
}

const MAX_FAILED_ATTEMPTS = 5;
const LOCKOUT_MS = 60_000;

function sendJson(ws: WebSocket, msg: SignalingServerMessage): void {
  ws.send(JSON.stringify(msg));
}

export class SignalingRoom extends DurableObject<Env> {
  private meta: RoomStateMeta | null = null;

  private async loadMeta(): Promise<RoomStateMeta | null> {
    if (this.meta) return this.meta;
    const stored = await this.ctx.storage.get<RoomStateMeta>('meta');
    if (stored) this.meta = stored;
    return this.meta;
  }

  private async saveMeta(meta: RoomStateMeta): Promise<void> {
    this.meta = meta;
    await this.ctx.storage.put('meta', meta);
  }

  async fetch(request: Request): Promise<Response> {
    if (request.headers.get('Upgrade') !== 'websocket') {
      return new Response('Expected WebSocket upgrade', { status: 426 });
    }

    const url = new URL(request.url);
    const roomId = url.pathname.split('/').pop() ?? 'default';

    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);

    // Hibernation-enabled WebSocket acceptance: 0 GB-s while idle
    this.ctx.acceptWebSocket(server);
    server.serializeAttachment({
      role: 'unauthenticated',
      roomId,
    } satisfies SocketAttachment);

    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, rawMessage: string | ArrayBuffer): Promise<void> {
    if (typeof rawMessage !== 'string') return;

    let msg: SignalingClientMessage;
    try {
      msg = JSON.parse(rawMessage) as SignalingClientMessage;
    } catch {
      sendJson(ws, { type: 'error', code: 'BAD_JSON', message: 'Invalid JSON payload' });
      return;
    }

    if (msg.type === 'ping') {
      sendJson(ws, { type: 'pong', ts: msg.ts });
      return;
    }

    const attachment = ws.deserializeAttachment() as SocketAttachment | null;
    const roomId = attachment?.roomId ?? 'default';

    if (msg.type === 'register_host') {
      // Replace any previous host socket in this room
      for (const existing of this.ctx.getWebSockets()) {
        if (existing === ws) continue;
        const att = existing.deserializeAttachment() as SocketAttachment | null;
        if (att?.role === 'host') {
          existing.close(1000, 'Replaced by new host');
        }
      }

      await this.saveMeta({
        passwordHash: msg.passwordHash,
        config: msg.config,
        failedAttempts: 0,
        lockedUntilMs: 0,
      });

      ws.serializeAttachment({ role: 'host', roomId } satisfies SocketAttachment);
      sendJson(ws, { type: 'host_registered', roomId });
      return;
    }

    if (msg.type === 'join_client') {
      const meta = await this.loadMeta();
      if (!meta) {
        sendJson(ws, {
          type: 'error',
          code: 'HOST_OFFLINE',
          message: 'Host is not online in this room.',
        });
        return;
      }

      const now = Date.now();
      if (meta.lockedUntilMs > now) {
        sendJson(ws, {
          type: 'error',
          code: 'RATE_LIMITED',
          message: 'Too many failed attempts. Try again shortly.',
        });
        return;
      }

      if (msg.passwordHash !== meta.passwordHash) {
        meta.failedAttempts += 1;
        if (meta.failedAttempts >= MAX_FAILED_ATTEMPTS) {
          meta.lockedUntilMs = now + LOCKOUT_MS;
          meta.failedAttempts = 0;
        }
        await this.saveMeta(meta);
        sendJson(ws, {
          type: 'error',
          code: 'INVALID_PASSWORD',
          message: 'Incorrect room password.',
        });
        return;
      }

      if (meta.failedAttempts > 0) {
        meta.failedAttempts = 0;
        await this.saveMeta(meta);
      }

      const hostSocket = this.findSocketByRole('host');
      if (!hostSocket) {
        sendJson(ws, {
          type: 'error',
          code: 'HOST_OFFLINE',
          message: 'Host disconnected.',
        });
        return;
      }

      // Single active client per room
      for (const existing of this.ctx.getWebSockets()) {
        if (existing === ws) continue;
        const att = existing.deserializeAttachment() as SocketAttachment | null;
        if (att?.role === 'client') {
          existing.close(1000, 'Replaced by new client');
        }
      }

      ws.serializeAttachment({ role: 'client', roomId } satisfies SocketAttachment);
      sendJson(ws, { type: 'client_joined', config: meta.config });
      sendJson(hostSocket, { type: 'peer_ready', role: 'client' });
      return;
    }

    // Relay SDP/ICE only for authenticated sockets
    if (!attachment || attachment.role === 'unauthenticated') {
      sendJson(ws, {
        type: 'error',
        code: 'UNAUTHORIZED',
        message: 'Authenticate before signaling.',
      });
      return;
    }

    const targetRole: Role = attachment.role === 'host' ? 'client' : 'host';
    const targetSocket = this.findSocketByRole(targetRole);
    if (!targetSocket) {
      sendJson(ws, {
        type: 'error',
        code: 'PEER_OFFLINE',
        message: `${targetRole} is not connected.`,
      });
      return;
    }

    if (msg.type === 'sdp_offer' || msg.type === 'sdp_answer' || msg.type === 'ice_candidate') {
      targetSocket.send(rawMessage);
    }
  }

  async webSocketClose(ws: WebSocket): Promise<void> {
    const attachment = ws.deserializeAttachment() as SocketAttachment | null;
    if (!attachment || attachment.role === 'unauthenticated') return;

    const peerRole: Role = attachment.role === 'host' ? 'client' : 'host';
    const peerSocket = this.findSocketByRole(peerRole);
    if (peerSocket) {
      sendJson(peerSocket, { type: 'peer_disconnected', role: attachment.role });
    }
  }

  private findSocketByRole(role: Role): WebSocket | null {
    for (const ws of this.ctx.getWebSockets()) {
      const att = ws.deserializeAttachment() as SocketAttachment | null;
      if (att?.role === role) return ws;
    }
    return null;
  }
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);

    if (url.pathname === '/health') {
      return Response.json({ ok: true, service: 'remote-honey-signaling' });
    }

    if (url.pathname === '/ice-servers') {
      const fallback = [
        { urls: 'stun:stun.cloudflare.com:3478' },
        { urls: 'stun:stun.l.google.com:19302' },
      ];
      if (env.CF_TURN_KEY_ID && env.CF_TURN_API_TOKEN) {
        try {
          const resp = await fetch(
            `https://rtc.live.cloudflare.com/v1/turn/keys/${env.CF_TURN_KEY_ID}/credentials/generate-ice-servers`,
            {
              method: 'POST',
              headers: {
                Authorization: `Bearer ${env.CF_TURN_API_TOKEN}`,
                'Content-Type': 'application/json',
              },
              body: JSON.stringify({ ttl: 86400 }),
            }
          );
          if (resp.ok) {
            const data = (await resp.json()) as { iceServers?: unknown[] };
            if (Array.isArray(data.iceServers) && data.iceServers.length > 0) {
              return Response.json(
                { iceServers: [...fallback, ...data.iceServers] },
                { headers: { 'Access-Control-Allow-Origin': '*' } }
              );
            }
          }
        } catch {
          // Fall back to STUN
        }
      }
      return Response.json(
        { iceServers: fallback },
        { headers: { 'Access-Control-Allow-Origin': '*' } }
      );
    }

    if (url.pathname.startsWith('/ws/')) {
      const roomId = decodeURIComponent(url.pathname.slice('/ws/'.length)).trim();
      if (!roomId || roomId.length > 128) {
        return new Response('Invalid roomId', { status: 400 });
      }
      const id = env.SIGNALING_ROOM.idFromName(roomId);
      const stub = env.SIGNALING_ROOM.get(id);
      return stub.fetch(request);
    }

    return new Response('RemoteHoney Signaling Worker', { status: 200 });
  },
};
