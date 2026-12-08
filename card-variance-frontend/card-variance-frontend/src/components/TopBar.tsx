import { NavLink, useNavigate } from "react-router-dom";
import { clearToken } from "../api";

// The bar at the top of every logged-in page
export default function TopBar() {
  const navigate = useNavigate();

  function logout() {
    clearToken();          // forget the login token
    navigate("/login");
  }

  return (
    <header className="top-bar">
      <span className="top-brand">Card Variance</span>
      <nav className="top-nav" aria-label="Main">
        <NavLink to="/dashboard">Dashboard</NavLink>
        <NavLink to="/upload">Upload</NavLink>
        <NavLink to="/catalogue">Catalogue</NavLink>
        <NavLink to="/find">Find cards</NavLink>
      </nav>
      <button type="button" className="logout-button" onClick={logout}>
        Log out
      </button>
    </header>
  );
}