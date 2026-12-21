import {
  encodeKeyEvent,
  encodeMouseButton,
  encodeMouseDelta,
  encodeMouseWheel,
} from '@remote-honey/protocol';

export interface InputControllerOptions {
  target: HTMLElement;
  sendPacket: (buf: ArrayBuffer) => void;
  sendMousePacket?: (buf: ArrayBuffer) => void;
  onLockChange: (locked: boolean) => void;
}

function fnv1a32(str: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < str.length; i++) {
    hash ^= str.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

export class FpsInputController {
  private target: HTMLElement;
  private sendPacket: (buf: ArrayBuffer) => void;
  private sendMousePacket: (buf: ArrayBuffer) => void;
  private onLockChange: (locked: boolean) => void;
  private locked = false;
  private pressedCodes = new Set<string>();
  private accumDx = 0;
  private accumDy = 0;
  private flushTimer: number | null = null;
  private skipFirstMove = false;

  constructor(opts: InputControllerOptions) {
    this.target = opts.target;
    this.sendPacket = opts.sendPacket;
    this.sendMousePacket = opts.sendMousePacket ?? opts.sendPacket;
    this.onLockChange = opts.onLockChange;
    this.attach();
  }

  async enterFpsMode(): Promise<void> {
    if (!document.fullscreenElement) {
      try {
        await this.target.requestFullscreen({ navigationUI: 'hide' });
      } catch {
        // Fullscreen may be denied in non-gesture contexts; continue to pointer lock
      }
    }

    try {
      await (
        this.target.requestPointerLock as (opts?: {
          unadjustedMovement?: boolean;
        }) => Promise<void> | void
      )({ unadjustedMovement: true });
    } catch {
      this.target.requestPointerLock();
    }
  }

  exitFpsMode(): void {
    if (document.pointerLockElement) {
      document.exitPointerLock();
    }
    if (document.fullscreenElement) {
      void document.exitFullscreen();
    }
  }

  private releaseAllKeys(): void {
    for (const code of this.pressedCodes) {
      this.sendPacket(encodeKeyEvent(fnv1a32(code), false));
    }
    this.pressedCodes.clear();
  }

  private handlePointerLockChange = (): void => {
    const nowLocked = document.pointerLockElement === this.target;
    if (this.locked && !nowLocked) {
      this.releaseAllKeys();
    }
    if (!this.locked && nowLocked) {
      this.skipFirstMove = true;
      this.accumDx = 0;
      this.accumDy = 0;
    }
    this.locked = nowLocked;
    this.onLockChange(this.locked);
  };

  private handleWindowBlur = (): void => {
    if (this.pressedCodes.size > 0) {
      this.releaseAllKeys();
    }
  };

  private flushMouse = (): void => {
    this.flushTimer = null;
    const sendX = Math.trunc(this.accumDx);
    const sendY = Math.trunc(this.accumDy);
    if (sendX !== 0 || sendY !== 0) {
      this.accumDx -= sendX;
      this.accumDy -= sendY;
      this.sendMousePacket(encodeMouseDelta(sendX, sendY));
    }
  };

  private handlePointerMove = (e: Event): void => {
    if (!this.locked) return;
    if (this.skipFirstMove) {
      this.skipFirstMove = false;
      return;
    }
    const pe = e as PointerEvent;
    const events = typeof pe.getCoalescedEvents === 'function' ? pe.getCoalescedEvents() : [pe];
    for (const item of events) {
      const mx = item.movementX;
      const my = item.movementY;
      // Guard against browser pointer-lock jump spikes
      if (Math.abs(mx) > 500 || Math.abs(my) > 500) continue;
      this.accumDx += mx;
      this.accumDy += my;
    }
    if (this.flushTimer === null && (Math.abs(this.accumDx) >= 1 || Math.abs(this.accumDy) >= 1)) {
      this.flushTimer = window.setTimeout(this.flushMouse, 4);
    }
  };

  private handleMouseDown = (e: MouseEvent): void => {
    if (!this.locked) return;
    e.preventDefault();
    this.flushMouse();
    this.sendPacket(encodeMouseButton(e.button, true));
  };

  private handleMouseUp = (e: MouseEvent): void => {
    if (!this.locked) return;
    e.preventDefault();
    this.flushMouse();
    this.sendPacket(encodeMouseButton(e.button, false));
  };

  private handleWheel = (e: WheelEvent): void => {
    if (!this.locked) return;
    e.preventDefault();
    this.sendPacket(encodeMouseWheel(Math.sign(e.deltaX) * 120, -Math.sign(e.deltaY) * 120));
  };

  private handleKeyDown = (e: KeyboardEvent): void => {
    if (!this.locked) return;
    if (e.ctrlKey && e.shiftKey && e.code === 'KeyM') {
      e.preventDefault();
      this.releaseAllKeys();
      this.exitFpsMode();
      return;
    }
    if (e.repeat) return;
    e.preventDefault();
    this.pressedCodes.add(e.code);
    this.sendPacket(encodeKeyEvent(fnv1a32(e.code), true));
  };

  private handleKeyUp = (e: KeyboardEvent): void => {
    if (!this.locked) return;
    e.preventDefault();
    this.pressedCodes.delete(e.code);
    this.sendPacket(encodeKeyEvent(fnv1a32(e.code), false));
  };

  private handleContextMenu = (e: MouseEvent): void => {
    if (this.locked) e.preventDefault();
  };

  private attach(): void {
    document.addEventListener('pointerlockchange', this.handlePointerLockChange);
    if ('onpointerrawupdate' in window) {
      this.target.addEventListener('pointerrawupdate', this.handlePointerMove);
    } else {
      this.target.addEventListener('pointermove', this.handlePointerMove);
    }
    this.target.addEventListener('mousedown', this.handleMouseDown);
    this.target.addEventListener('mouseup', this.handleMouseUp);
    this.target.addEventListener('wheel', this.handleWheel, { passive: false });
    this.target.addEventListener('contextmenu', this.handleContextMenu);
    window.addEventListener('keydown', this.handleKeyDown);
    window.addEventListener('keyup', this.handleKeyUp);
    window.addEventListener('blur', this.handleWindowBlur);
  }

  destroy(): void {
    if (this.flushTimer !== null) {
      window.clearTimeout(this.flushTimer);
      this.flushTimer = null;
    }
    this.releaseAllKeys();
    document.removeEventListener('pointerlockchange', this.handlePointerLockChange);
    this.target.removeEventListener('pointerrawupdate', this.handlePointerMove);
    this.target.removeEventListener('pointermove', this.handlePointerMove);
    this.target.removeEventListener('mousedown', this.handleMouseDown);
    this.target.removeEventListener('mouseup', this.handleMouseUp);
    this.target.removeEventListener('wheel', this.handleWheel);
    this.target.removeEventListener('contextmenu', this.handleContextMenu);
    window.removeEventListener('keydown', this.handleKeyDown);
    window.removeEventListener('keyup', this.handleKeyUp);
    window.removeEventListener('blur', this.handleWindowBlur);
    this.exitFpsMode();
  }
}
