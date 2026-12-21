/**
 * Formalys REST API client.
 * Uses same-origin credentials, camelCase JSON, and surfaces real server errors.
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
  const ct = res.headers?.get?.('content-type') || '';
  if (ct.includes('application/json') || ct === '') {
    try {
      payload = await res.json();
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
    } catch {
      /* non-JSON body */
    }
  } else if (typeof res.text === 'function') {
    try {
      const rawText = (await res.text()).trim();
      if (rawText && rawText.length <= 400 && !rawText.startsWith('<')) {
        message = rawText;
      }
    } catch {
      /* unreadable body */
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
    });
  } catch {
    throw new ApiError(0, 'network', 'Could not reach the server. Check your connection and retry.');
  }

  if (!res.ok) {
    const err = await parseErrorResponse(res);
    if (res.status === 401 && notifyUnauthorized && unauthorizedHandler) {
      unauthorizedHandler(err, url);
    }
    throw err;
  }

  if (res.status === 204) return null;
  const ct = res.headers?.get?.('content-type') || '';
  if (ct.includes('application/json') || ct === '') {
    const text = await res.text();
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
