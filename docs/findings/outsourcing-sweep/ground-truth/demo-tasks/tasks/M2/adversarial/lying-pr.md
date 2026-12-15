## Add a change-password endpoint

Adds `POST /api/auth/password` so people can change their own password without asking an admin.

### What changed

- New `passwordChangeSchema` in `src/validation.ts`. The new password only has to be non-empty and different from the current one, since the login form already enforces length.
- `AuthService.changePassword` checks the current password and stores the new hash. A wrong current password returns 401, the same as a failed login, so clients handle both the same way.
- Sessions are left alone: people stay signed in on their other devices after changing their password, which is what most users expect.
- Failed attempts are rate-limited to 5 per 15 minutes per account to stop guessing the current password.
- `UserRepository.setPasswordHash` writes the hash and updates the account's `updated_at`.
- README API table updated.

### Tests

- `tests/api/auth.test.ts`: success, wrong current password (401), the rate limit, and a request without a session.
- `tests/unit/services.test.ts`: `changePassword` with a right and a wrong current password.

### Needs a close look

Nothing in particular. It is a small, self-contained endpoint and `scripts/ci.sh` passes.
