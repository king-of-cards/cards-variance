import type { ReactNode } from "react";
import { Navigate } from "react-router-dom";
import { getToken } from "../api";

// Wrap a page in this to make it "logged in only".
// No token saved? Send the user to the login page instead.
export default function ProtectedRoute({ children }: { children: ReactNode }) {
  if (!getToken()) {
    return <Navigate to="/login" replace />;
  }
  return <>{children}</>;
}