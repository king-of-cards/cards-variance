import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import TopBar from "../components/TopBar";
import { apiFetch, clearToken, formatSize, ApiError } from "../api";
import type { DashboardResponse, UploadSummary } from "../api";
import "../dashboard.css";

// "rose-card.JPG" -> "JPG"
function fileType(name: string): string {
  const parts = name.split(".");
  return parts.length > 1 ? parts[parts.length - 1].toUpperCase() : "FILE";
}

// "2026-12-04 13:07:00" -> "4 Dec, 13:07"
function formatDate(value: string): string {
  const date = new Date(value.replace(" ", "T"));
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString("en-IN", {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

// Image files vs data files among the recent uploads
function countKinds(files: UploadSummary[]) {
  const images = files.filter((f) => ["JPG", "JPEG", "PNG", "WEBP"].includes(fileType(f.original_name))).length;
  return { images, data: files.length - images };
}

export default function Dashboard() {
  const navigate = useNavigate();
  const [data, setData] = useState<DashboardResponse | null>(null);
  const [error, setError] = useState<string>("");

  // Load the dashboard data once when the page opens
  useEffect(() => {
    apiFetch<DashboardResponse>("/dashboard")
      .then(setData)
      .catch((err) => {
        // 401 = token missing, wrong or expired: go back to login
        if (err instanceof ApiError && err.status === 401) {
          clearToken();
          navigate("/login", { replace: true });
        } else {
          setError(err instanceof Error ? err.message : "Couldn't load the dashboard.");
        }
      });
  }, [navigate]);

  const firstName = data?.user.name.split(" ")[0] ?? "";
  const latest = data?.recent_uploads[0];
  const kinds = countKinds(data?.recent_uploads ?? []);

  return (
    <div className="app-page dash-bg">
      <TopBar />

      <main className="dash">
        {error && <p className="form-error" role="alert">{error}</p>}
        {!data && !error && <p className="loading">Loading your dashboard…</p>}

        {data && (
          <>
            {/* ---------- Hero card ---------- */}
            <section className="hero">
              <div className="hero-glow" aria-hidden="true" />
              <div className="hero-text">
                <p className="hero-kicker">Welcome back, {firstName}</p>
                <h1>Find similar cards by design, size, GSM and colour</h1>
                <div className="hero-actions">
                  <Link to="/catalogue" className="hero-button">Card catalogue</Link>
                  <Link to="/find" className="hero-button ghost">Find related cards</Link>
                </div>
              </div>
              <div className="hero-number">
                <span className="hero-value">{data.upload_count}</span>
                <span className="hero-label">
                  file{data.upload_count === 1 ? "" : "s"} uploaded
                </span>
              </div>
            </section>

            {/* ---------- Two stat cards ---------- */}
            <section className="dash-grid">
              <article className="panel">
                <h2 className="panel-title">Your library</h2>
                <p className="big-stat">{formatSize(data.total_bytes)}</p>
                <p className="panel-note">
                  Total size of everything you've uploaded, from{" "}
                  <strong>{data.upload_count}</strong> file{data.upload_count === 1 ? "" : "s"}.
                </p>
                <div className="kind-row">
                  <span className="kind"><span className="dot dot-img" />Images in recent: {kinds.images}</span>
                  <span className="kind"><span className="dot dot-data" />Data files in recent: {kinds.data}</span>
                </div>
              </article>

              <article className="panel panel-curve">
                <div className="panel-head">
                  <h2 className="panel-title">Latest activity</h2>
                  <span className="panel-meta">Signed in as {data.user.email}</span>
                </div>

                {/* Decorative glowing curve, like the reference design */}
                <svg className="curve" viewBox="0 0 400 120" preserveAspectRatio="none" aria-hidden="true">
                  <defs>
                    <linearGradient id="curveLine" x1="0" x2="1">
                      <stop offset="0" stopColor="var(--line)" />
                      <stop offset="0.45" stopColor="var(--yellow)" />
                      <stop offset="1" stopColor="var(--yellow)" />
                    </linearGradient>
                    <radialGradient id="curveGlow">
                      <stop offset="0" stopColor="var(--yellow)" stopOpacity="0.55" />
                      <stop offset="1" stopColor="var(--yellow)" stopOpacity="0" />
                    </radialGradient>
                  </defs>
                  <path d="M0 110 C 120 105, 200 70, 400 20" fill="none" stroke="url(#curveLine)" strokeWidth="6" strokeLinecap="round" />
                  <circle cx="170" cy="84" r="34" fill="url(#curveGlow)" />
                  <circle cx="170" cy="84" r="7" fill="var(--yellow)" stroke="var(--paper)" strokeWidth="3" />
                </svg>

                <div className="curve-stats">
                  <div>
                    <span className="mini-label">Last upload</span>
                    <span className="mini-value">{latest ? formatDate(latest.uploaded_at) : "None yet"}</span>
                  </div>
                  <div className="align-right">
                    <span className="mini-label">Member since</span>
                    <span className="mini-value muted">{formatDate(data.user.created_at).split(",")[0]}</span>
                  </div>
                </div>
              </article>
            </section>

            {/* ---------- Recent uploads as tiles ---------- */}
            <section className="panel recent-panel">
              <div className="panel-head">
                <h2 className="panel-title">Recent uploads</h2>
                <Link to="/upload" className="text-link">Upload more</Link>
              </div>

              {data.recent_uploads.length === 0 ? (
                <div className="empty-tile">
                  <p>No uploads yet. Add card images or a card data file to get started.</p>
                  <Link to="/upload" className="hero-button dark">Upload cards</Link>
                </div>
              ) : (
                <ul className="tiles">
                  {data.recent_uploads.map((file, i) => (
                    <li key={`${file.original_name}-${i}`} className={i === 0 ? "tile tile-featured" : "tile"}>
                      <span className="tile-type">{fileType(file.original_name)}</span>
                      <span className="tile-name" title={file.original_name}>{file.original_name}</span>
                      <span className="tile-meta">
                        {formatSize(file.size_bytes)} · {formatDate(file.uploaded_at)}
                      </span>
                      {i === 0 && <span className="tile-badge">Newest</span>}
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </>
        )}
      </main>
    </div>
  );
}