/**
 * Session, metadata, and account/app/object-partitioned private state store.
 *
 * All private state (drafts, cache, undo stacks, recent/favorite items, view state)
 * is strictly partitioned by account -> app -> model -> object, and wiped completely
 * whenever the signed-in identity changes, expires, or signs out.
 */

export function accountIdentityKey(user) {
  if (!user) return null;
  if (user.id !== undefined && user.id !== null) {
    return `${String(user.id)}:${String(user.email || user.username || '').toLowerCase()}`;
  }
  const email = String(user.email || user.username || '').trim().toLowerCase();
  return email || null;
}

export function makePartitionKey({ account, app = '_global', model = '_default', object = '_root' }) {
  const safe = (v) => encodeURIComponent(String(v ?? '_'));
  return `${safe(account)}::${safe(app)}::${safe(model)}::${safe(object)}`;
}

export class ScopedStateStore {
  constructor() {
    this._activeAccount = null;
    this._buckets = new Map();
    this._dirtyGuards = new Map();
    this._clearListeners = new Set();
  }

  onClear(fn) {
    if (typeof fn !== 'function') return () => {};
    this._clearListeners.add(fn);
    return () => this._clearListeners.delete(fn);
  }

  activeAccount() {
    return this._activeAccount;
  }

  /**
   * Switches the active account identity. Any change wipes all private state
   * and dirty guards belonging to the previous identity.
   * Returns true if an identity change occurred and private state was cleared.
   */
  syncAccount(user) {
    const next = accountIdentityKey(user);
    if (this._activeAccount !== next) {
      const changed = this._activeAccount !== null || next === null;
      this.clearAll();
      this._activeAccount = next;
      return changed;
    }
    return false;
  }

  clearAll() {
    this._buckets.clear();
    this._dirtyGuards.clear();
    this._activeAccount = null;
    for (const fn of this._clearListeners) {
      try { fn(); } catch { /* ignore cleanup error */ }
    }
  }

  _requireAccount() {
    if (!this._activeAccount) {
      throw new Error('Cannot store private state without an authenticated account.');
    }
    return this._activeAccount;
  }

  key(scope) {
    const account = this._requireAccount();
    return makePartitionKey({
      account,
      app: scope?.app ?? '_global',
      model: scope?.model ?? '_default',
      object: scope?.object ?? '_root',
    });
  }

  get(scope, fallback = undefined) {
    if (!this._activeAccount) return fallback;
    const k = this.key(scope);
    return this._buckets.has(k) ? this._buckets.get(k) : fallback;
  }

  set(scope, value) {
    const k = this.key(scope);
    this._buckets.set(k, value);
    return k;
  }

  delete(scope) {
    if (!this._activeAccount) return false;
    return this._buckets.delete(this.key(scope));
  }

  entriesForApp(app) {
    if (!this._activeAccount) return [];
    const prefix = `${encodeURIComponent(this._activeAccount)}::${encodeURIComponent(String(app))}::`;
    const result = [];
    for (const [k, v] of this._buckets.entries()) {
      if (k.startsWith(prefix)) result.push([k, v]);
    }
    return result;
  }

  /**
   * Register or clear a dirty-draft marker for a partitioned scope.
   * `guard` can be boolean or a function returning boolean.
   */
  setDirty(scope, dirty, label = '') {
    if (!this._activeAccount) return;
    const k = this.key(scope);
    if (!dirty) {
      this._dirtyGuards.delete(k);
    } else {
      this._dirtyGuards.set(k, {
        check: typeof dirty === 'function' ? dirty : () => Boolean(dirty),
        label: String(label || ''),
      });
    }
  }

  hasDirty() {
    for (const entry of this._dirtyGuards.values()) {
      try {
        if (entry.check()) return true;
      } catch {
        return true;
      }
    }
    return false;
  }

  dirtyLabels() {
    const labels = [];
    for (const entry of this._dirtyGuards.values()) {
      try {
        if (entry.check() && entry.label) labels.push(entry.label);
      } catch {
        if (entry.label) labels.push(entry.label);
      }
    }
    return labels;
  }

  clearDirtyFor(scope) {
    if (!this._activeAccount) return;
    this._dirtyGuards.delete(this.key(scope));
  }

  size() {
    return this._buckets.size;
  }
}

export function createAppState() {
  const scoped = new ScopedStateStore();
  const state = {
    context: null,
    contextError: null,
    setup: null,
    user: null,
    meta: null,
    metaError: null,
    metaLoading: false,
    navPrefs: { favorites: [], recent: [] },
    localeReloadFailed: false,
    banner: null,
    sidebarCollapsed: false,
    mobileDrawerOpen: false,
    scoped,

    /**
     * Clears every piece of private session and workspace data.
     */
    clearPrivate() {
      scoped.clearAll();
      state.user = null;
      state.meta = null;
      state.metaError = null;
      state.metaLoading = false;
      state.navPrefs = { favorites: [], recent: [] };
      state.localeReloadFailed = false;
      state.mobileDrawerOpen = false;
    },

    /**
     * Applies a newly fetched /api/me payload, wiping private state if the identity changed.
     * Returns true when identity changed from a prior signed-in account.
     */
    applyUser(nextUser) {
      const prevKey = accountIdentityKey(state.user);
      const nextKey = accountIdentityKey(nextUser);
      const identityChanged = prevKey !== null && prevKey !== nextKey;
      if (identityChanged || nextUser === null) {
        state.clearPrivate();
      }
      scoped.syncAccount(nextUser);
      state.user = nextUser;
      return identityChanged;
    },
  };
  return state;
}
