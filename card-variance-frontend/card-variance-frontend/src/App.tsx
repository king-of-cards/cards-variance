import { BrowserRouter, Routes, Route, Navigate } from "react-router-dom";
import Login from "./pages/Login";
import Register from "./pages/Register";
import Dashboard from "./pages/Dashboard";
import Upload from "./pages/Upload";
import Catalogue from "./pages/Catalogue";
import FindCards from "./pages/FindCards";
import ProtectedRoute from "./components/ProtectedRoute";
import { getToken } from "./api";
import "./auth.css";

export default function App() {
  return (
    <BrowserRouter>
      <Routes>
        {/* Logged in? Go to the dashboard. Otherwise, to login. */}
        <Route path="/" element={<Navigate to={getToken() ? "/dashboard" : "/login"} replace />} />

        <Route path="/login" element={<Login />} />
        <Route path="/register" element={<Register />} />

        {/* Public page for customers: no login needed */}
        <Route path="/find" element={<FindCards />} />

        {/* Logged-in only pages */}
        <Route path="/dashboard" element={<ProtectedRoute><Dashboard /></ProtectedRoute>} />
        <Route path="/upload" element={<ProtectedRoute><Upload /></ProtectedRoute>} />
        <Route path="/catalogue" element={<ProtectedRoute><Catalogue /></ProtectedRoute>} />

        {/* Any other address goes back to the start */}
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </BrowserRouter>
  );
}