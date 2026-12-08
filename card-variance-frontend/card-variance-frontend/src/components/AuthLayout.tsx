import type { ReactNode } from "react";

// The "props" (inputs) this component accepts, and their types.
// The "?" means subtitle is optional.
type AuthLayoutProps = {
  title: string;
  subtitle?: string;
  children: ReactNode; // anything React can display (the form)
  footer: ReactNode;
};

// Shared layout for the login and register pages:
// a print-proof panel on the left, the form on the right.
export default function AuthLayout({ title, subtitle, children, footer }: AuthLayoutProps) {
  return (
    <div className="auth-page">
      <aside className="proof-panel" aria-hidden="true">
        <div className="proof-sheet">
          <span className="crop tl" />
          <span className="crop tr" />
          <span className="crop bl" />
          <span className="crop br" />

          <p className="proof-brand">King of Cards</p>
          <p className="proof-title">Card Variance</p>
          <p className="proof-note">Find similar cards by design, size, GSM and colour.</p>

          <div className="colour-bar">
            <span className="c" />
            <span className="m" />
            <span className="y" />
            <span className="k" />
          </div>
        </div>
      </aside>

      <main className="auth-main">
        <div className="auth-box">
          <h1>{title}</h1>
          {subtitle && <p className="auth-subtitle">{subtitle}</p>}
          {children}
          <p className="auth-footer">{footer}</p>
        </div>
      </main>
    </div>
  );
}