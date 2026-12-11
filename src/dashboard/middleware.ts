import { getCookie, type Context, type Next } from './http.js'
import { getSession, type Session } from './auth.js'
import { SESSION_COOKIE } from './routes/auth.js'

// La sesión se guarda en c.set()/get() bajo esta key, casteada en cada
// handler que la necesita.
export const SESSION_KEY = 'session'

export async function requireAuth(c: Context, next: Next) {
  const token   = getCookie(c, SESSION_COOKIE)
  const session = getSession(token)
  if (!session) return c.json({ error: 'No autenticado' }, 401)
  c.set(SESSION_KEY, session)
  return next()
}

export async function requireOwner(c: Context, next: Next) {
  const session = c.get(SESSION_KEY) as Session
  if (session.role !== 'owner') return c.json({ error: 'Solo el owner puede acceder' }, 403)
  return next()
}

export function getSessionFrom(c: Context): Session {
  return c.get(SESSION_KEY) as Session
}
