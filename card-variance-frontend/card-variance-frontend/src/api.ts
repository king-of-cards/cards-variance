// Everything the frontend needs to talk to the Rust backend.

// Set VITE_API_URL in a .env file when the backend runs somewhere else
export const API_URL: string =
  import.meta.env.VITE_API_URL ?? "http://localhost:8080";

const TOKEN_KEY = "cv_token";

// ---------- Types (these match the Rust structs) ----------

export type User = {
  id: number;
  name: string;
  email: string;
  created_at: string;
};

export type AuthResponse = {
  token: string;
  user: User;
};

export type UploadSummary = {
  original_name: string;
  size_bytes: number;
  uploaded_at: string;
};

export type DashboardResponse = {
  user: User;
  upload_count: number;
  total_bytes: number;
  recent_uploads: UploadSummary[];
};

// ---------- Card catalogue (staff) ----------

export type ImportStatus = {
  running: boolean;
  total: number;
  done: number;
  failed: number;
  started_at: number | null;
  finished_at: number | null;
};

export type CatalogStatus = {
  job: ImportStatus;
  total: number;
  ready: number;
  pending: number;
  failed: number;
};

export type RowProblem = { line: number; sku: string; reason: string };

export type ImportResponse = {
  message: string;
  rows_read: number;
  queued: number;
  unchanged: number;
  problems: RowProblem[];
};

export type ImageResult = {
  file: string;
  sku: string;
  ok: boolean;
  error: string | null;
};

export type CardStatus = "ready" | "pending" | "failed";

export type CardRow = {
  sku: string;
  name: string | null;
  image_url: string;
  size_label: string | null;
  color_label: string | null;
  design_label: string | null;
  height_cm: number | null;
  width_cm: number | null;
  weight_g: number | null;
  gsm: string | null;
  status: CardStatus;
  error: string | null;
  updated_at: string;
};

// ---------- Related cards (public) ----------

export type CardHit = {
  sku: string;
  name: string | null;
  image_url: string;
  score: number; // 0..100
  palette: string[];
  size_label: string | null;
  color_label: string | null;
  design_label: string | null;
  dimensions: string | null; // "29 x 23 cm"
  gsm: string | null;
  weight_g: number | null;
};

export type GroupKey = "color" | "size" | "design" | "image";

export type RelatedGroup = {
  key: GroupKey;
  title: string;
  description: string;
  items: CardHit[];
};

export type RelatedResponse = {
  query: {
    kind: "sku" | "image" | "link";
    sku: string | null;
    name: string | null;
    image_url: string | null;
    palette: string[];
    size_label: string | null;
    shape: string;
    dimensions: string | null;
    gsm: string | null;
    weight_g: number | null;
  };
  matched: CardHit | null;
  groups: RelatedGroup[];
};

// ---------- The login token ----------
// Saved in the browser so the user stays logged in after a refresh.

export function getToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}

export function saveToken(token: string) {
  localStorage.setItem(TOKEN_KEY, token);
}

export function clearToken() {
  localStorage.removeItem(TOKEN_KEY);
}

// ---------- Errors ----------

// An error from the backend, with its HTTP status (401, 409, ...)
export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

// ---------- Sending requests ----------

// Sends a request to the backend and returns the JSON reply as type T.
// It adds the login token automatically, and turns the backend's
// { "error": "..." } replies into an ApiError.
export async function apiFetch<T>(
  path: string,
  options: RequestInit = {},
): Promise<T> {
  const headers = new Headers(options.headers);
  const token = getToken();
  if (token) headers.set("Authorization", `Bearer ${token}`);

  let res: Response;
  try {
    res = await fetch(`${API_URL}${path}`, { ...options, headers });
  } catch {
    // fetch only throws here when it can't reach the server at all
    throw new ApiError(
      0,
      `Couldn't reach the server at ${API_URL}. Check that the backend is running.`,
    );
  }

  if (!res.ok) {
    const body = await res.json().catch(() => null);
    throw new ApiError(
      res.status,
      body?.error ?? "Something went wrong. Try again.",
    );
  }

  return res.json() as Promise<T>;
}

// Shortcut for sending JSON with POST
export function postJson<T>(path: string, data: unknown): Promise<T> {
  return apiFetch<T>(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(data),
  });
}

// Shopify's image server can send a smaller copy, which loads much faster.
// Other links are left as they are.
export function thumb(url: string, width = 400): string {
  try {
    const u = new URL(url);
    if (u.hostname === "cdn.shopify.com" && !u.searchParams.has("width")) {
      u.searchParams.set("width", String(width));
      return u.toString();
    }
  } catch {
    // not a full link: use it as it is
  }
  return url;
}

// "300,270" -> "300/270 GSM"
export function formatGsm(gsm: string | null): string | null {
  return gsm ? `${gsm.split(",").join("/")} GSM` : null;
}

// Turns 2048 into "2.0 KB", etc.
export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
