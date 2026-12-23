/**
 * Formalys REST API client.
 * Uses same-origin credentials, camelCase JSON, and surfaces real server errors
 * (including plain-text Axum deserialization errors).
 * Never logs passwords, tokens, codes, secrets, or emails.
 */

export class ApiError extends Error {
  constructor(status, code, message, details = [], payload = null) {
    super(message || `HTTP ${status}`);
    this.name = 'ApiError';
    this.status = status;
    this.code = code || `http_${status}`;
    this.details = details;
    this.payload = payload;
  }
}

let unauthorizedHandler = null;

export function setUnauthorizedHandler(fn) {
  unauthorizedHandler = typeof fn === 'function' ? fn : null;
}

async function parseErrorResponse(res) {
  let code = `http_${res.status}`;
  let message = res.statusText || `HTTP ${res.status}`;
  const details = [];
  let payload = null;

  let rawText = '';
  if (typeof res.text === 'function') {
    try {
      rawText = await res.text();
    } catch {
      rawText = '';
    }
  } else if (typeof res.json === 'function') {
    try {
      payload = await res.json();
    } catch {
      payload = null;
    }
  }

  if (payload === null && rawText) {
    try {
      payload = JSON.parse(rawText);
    } catch {
      const trimmed = rawText.trim();
      if (trimmed && trimmed.length <= 400 && !trimmed.startsWith('<')) {
        message = trimmed;
      }
    }
  }

  if (payload && typeof payload === 'object') {
    if (typeof payload.code === 'string' && payload.code) code = payload.code;
    if (typeof payload.error === 'string' && payload.error) message = payload.error;
    else if (typeof payload.message === 'string' && payload.message) message = payload.message;
    if (Array.isArray(payload.diagnostics)) {
      for (const d of payload.diagnostics) {
        details.push(`${d.path ?? '/'}: ${d.message ?? 'Invalid value'}`);
      }
    }
    if (Array.isArray(payload.errors)) {
      for (const d of payload.errors) {
        details.push(`${d.name ?? 'item'}: ${d.error ?? 'Invalid'}`);
      }
    }
    if (Array.isArray(payload.registryErrors)) {
      for (const d of payload.registryErrors) {
        details.push(`${d.name ?? 'artifact'}: ${d.error ?? 'Invalid'}`);
      }
    }
  }

  const fullMessage = details.length ? `${message}\n${details.join('\n')}` : message;
  return new ApiError(res.status, code, fullMessage, details, payload);
}

export async function request(method, url, options = {}) {
  const {
    body = undefined,
    headers = {},
    notifyUnauthorized = true,
    rawBody = false,
    signal = undefined,
  } = options;

  const reqHeaders = { ...headers };
  let fetchBody;
  if (rawBody) {
    fetchBody = body;
  } else if (body !== undefined) {
    reqHeaders['Content-Type'] = 'application/json';
    fetchBody = JSON.stringify(body);
  }

  let res;
  try {
    res = await fetch(url, {
      method,
      headers: reqHeaders,
      body: fetchBody,
      credentials: 'same-origin',
      signal,
    });
  } catch (err) {
    if (err?.name === 'AbortError' || signal?.aborted) {
      throw new ApiError(0, 'aborted', 'Request aborted.');
    }
    throw new ApiError(0, 'network', 'Could not reach the server. Check your connection and retry.');
  }

  if (!res.ok) {
    const err = await parseErrorResponse(res);
    if (res.status === 401 && notifyUnauthorized && unauthorizedHandler) {
      await unauthorizedHandler(err, url);
    }
    throw err;
  }

  if (res.status === 204) return null;
  const ct = res.headers?.get?.('content-type') || '';
  if (ct.includes('application/json') || ct === '') {
    const text = typeof res.text === 'function' ? await res.text() : '';
    if (!text) return null;
    try {
      return JSON.parse(text);
    } catch {
      return text;
    }
  }
  return res.text();
}

export const api = {
  get: (url, opts) => request('GET', url, opts),
  post: (url, body, opts) => request('POST', url, { ...opts, body }),
  put: (url, body, opts) => request('PUT', url, { ...opts, body }),
  patch: (url, body, opts) => request('PATCH', url, { ...opts, body }),
  delete: (url, body, opts) => request('DELETE', url, { ...opts, body }),
  postForm: (url, formData, opts) =>
    request('POST', url, { ...opts, body: formData, rawBody: true }),
  postBinary: (url, blobOrFile, headers = {}, opts = {}) =>
    request('POST', url, {
      ...opts,
      body: blobOrFile,
      rawBody: true,
      headers: { 'Content-Type': 'application/octet-stream', ...headers },
    }),
};
