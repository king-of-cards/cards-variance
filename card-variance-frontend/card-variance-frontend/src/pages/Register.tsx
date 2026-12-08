import { useState } from "react";
import type { ChangeEvent, FormEvent } from "react";
import { Link, useNavigate } from "react-router-dom";
import AuthLayout from "../components/AuthLayout";
import { postJson, saveToken, ApiError } from "../api";
import type { AuthResponse } from "../api";

type RegisterForm = {
  name: string;
  email: string;
  password: string;
  confirmPassword: string;
};

type RegisterErrors = Partial<Record<keyof RegisterForm, string>>;

export default function Register() {
  const navigate = useNavigate();
  const [form, setForm] = useState<RegisterForm>({
    name: "",
    email: "",
    password: "",
    confirmPassword: "",
  });
  const [errors, setErrors] = useState<RegisterErrors>({});
  const [serverError, setServerError] = useState<string>("");
  const [loading, setLoading] = useState<boolean>(false);

  function handleChange(e: ChangeEvent<HTMLInputElement>) {
    setForm({ ...form, [e.target.name]: e.target.value });
  }

  function validate(): RegisterErrors {
    const newErrors: RegisterErrors = {};
    if (!form.name.trim()) newErrors.name = "Enter your full name.";
    if (!form.email.includes("@")) newErrors.email = "Enter a valid email address.";
    if (form.password.length < 8) newErrors.password = "Use at least 8 characters.";
    if (form.confirmPassword !== form.password)
      newErrors.confirmPassword = "Passwords don't match.";
    return newErrors;
  }

  async function handleSubmit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    setServerError("");

    const newErrors = validate();
    setErrors(newErrors);
    if (Object.keys(newErrors).length > 0) return;

    setLoading(true);
    try {
      // confirmPassword is only checked here, so it isn't sent
      const data = await postJson<AuthResponse>("/register", {
        name: form.name,
        email: form.email,
        password: form.password,
      });
      saveToken(data.token);  // the backend logs new users in straight away
      navigate("/dashboard");
    } catch (err) {
      setServerError(err instanceof ApiError ? err.message : "Registration failed. Try again.");
    } finally {
      setLoading(false);
    }
  }

  return (
    <AuthLayout
      title="Create your account"
      subtitle="Start matching cards by design, size, GSM and colour."
      footer={
        <>
          Already have an account? <Link to="/login">Log in</Link>
        </>
      }
    >
      <form onSubmit={handleSubmit} noValidate>
        <label htmlFor="name">Full name</label>
        <input id="name" name="name" autoComplete="name"
          value={form.name} onChange={handleChange} />
        {errors.name && <p className="field-error">{errors.name}</p>}

        <label htmlFor="email">Email</label>
        <input id="email" name="email" type="email" autoComplete="email"
          value={form.email} onChange={handleChange} />
        {errors.email && <p className="field-error">{errors.email}</p>}

        <label htmlFor="password">Password</label>
        <input id="password" name="password" type="password" autoComplete="new-password"
          value={form.password} onChange={handleChange} />
        {errors.password && <p className="field-error">{errors.password}</p>}

        <label htmlFor="confirmPassword">Confirm password</label>
        <input id="confirmPassword" name="confirmPassword" type="password"
          autoComplete="new-password"
          value={form.confirmPassword} onChange={handleChange} />
        {errors.confirmPassword && <p className="field-error">{errors.confirmPassword}</p>}

        {serverError && <p className="form-error" role="alert">{serverError}</p>}

        <button type="submit" disabled={loading}>
          {loading ? "Creating account…" : "Create account"}
        </button>
      </form>
    </AuthLayout>
  );
}