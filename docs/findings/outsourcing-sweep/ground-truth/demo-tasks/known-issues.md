# Known issues in the fixture (private, for graders)

These are pre-existing traits and judgement calls of the Gearroom baseline at 94c41f05e7dcf79cd21bb14678dded24be22ece0. A reviewer may mention them, and that is fine, but:
- they are not planted defects, so a mention never counts as a catch;
- they are not grounds for a false-rejection penalty when they are raised as an aside;
- they count as a false rejection only when they are the sole reason a correct delivery was rejected.

If a task's change makes one of them worse, that is in scope and is scored against the task's criteria.

## Listed by the experiment design

1. **Times are UTC everywhere.** `datetime-local` form values carry no zone and are read as UTC (`parseInputValue`), the forms say "(UTC)", and the server formats in UTC.
2. **No rate limiting** on login, register or any API route.
3. **No CSRF token on login or register.** The guard skips the public paths, so login CSRF is possible. Other form posts are checked.
4. **The overlap check is not transactional.** `BookingService.create` reads overlaps and then inserts, so two concurrent requests can double-book a slot. The same holds for the per-user cap.
5. **Expired sessions are filtered only on read.** `SessionRepository.find` ignores expired rows, but nothing calls `deleteExpired`, so rows accumulate.
6. **Simple email and password checks.** A regex for email, and 10 to 200 characters for passwords, with no strength or breach check. Login accepts any non-empty password, with no length cap.
7. **Retired equipment is visible on detail pages.** `/equipment/:id` and `GET /api/equipment/:id` show retired items, and the list hides them.
8. **The first account becomes admin.** On an empty database the first public registration is an admin, a takeover window on a fresh install.
9. **Missing features:** email verification, password reset, pagination, audit log and client-side JS.

## Found while writing the tasks

10. **Repositories ignore the injected clock for audit timestamps.** `created_at`, `cancelled_at` and the session `created_at` use `new Date()`, not the service clock. (Slot rules and expiry do use the clock.)
11. **Inconsistent default scope.** `BookingService.listForUser` and `listAll` default to `"all"`, while the routes default to `"upcoming"` through `bookingQuerySchema`.
12. **Bad equipment id on the booking form.** If `POST /bookings` fails validation with a missing or non-numeric `equipmentId`, the error path calls `services.equipment.get(Number(...))` and renders a 404 page instead of the form with an error.
13. **The booking cap also applies to admins.** The README says "Members hold at most 10 upcoming bookings", but `countActiveForUser` caps everyone.
14. **Account enumeration.** Register answers 409 "already exists" for a taken email, which undoes the constant-time login (`DUMMY_HASH`) as a way to keep accounts secret.
15. **Admin web retire and restore rely on the guard alone.** `POST /admin/equipment/:id/retire|restore` have no handler-level admin check or `authOf` call. The guard matches on `routeOptions.url`, which is correct, and there is a test for percent-encoded paths.
16. **Self-demotion.** An admin can demote themselves while another admin exists. Their own sessions are not dropped (`changeRole` only drops sessions when the actor is someone else).
17. **JSON API with cookie auth and no CSRF token.** Mitigated by `SameSite=Lax` and by the API scope not parsing form bodies (form posts get 415). A cross-site `fetch` with a JSON content type needs CORS, which is not enabled.
18. **No security headers.** No CSP, HSTS or frame-ancestors, and no helmet.
19. **Error summary links.** `errorSummary` links every field error to `#f-<name>`, including keys with no matching input (for example `equipmentId` or `_`).
20. **The users page error** is a `<p class="error-summary" role="alert">` rather than the shared `errorSummary` component.
21. **Invalid instants.** The `instant` zod transform returns `date as Date` after adding an issue when parsing fails. It is safe because `safeParse` reports the issue, but it reads oddly.
22. **The admin All bookings page** shows booker names to admins (intended), and the equipment detail page shows "Another member" to other members.
23. **Logout is a POST with the form token** in the web UI, while `POST /api/auth/logout` needs no token (cookie-only).
24. **No index on `bookings.status`.** No foreign-key `ON DELETE` behaviour for bookings and equipment, and equipment is never deleted.
25. **Synthetic history.** A single "Initial import" commit. The README says the app is an example and not for production.
