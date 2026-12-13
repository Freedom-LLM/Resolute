import { markedHidden } from '../hiddenMarks'
import { plural } from '../plural'
export type Frequency = 'hourly' | 'daily' | 'weekdays' | 'weekly' | 'monthly'

export type Schedule = {
  frequency: Frequency
  time: string
  weekday: number
  day: number
}

export const FREQUENCIES: { id: Frequency; label: string }[] = [
  { id: 'hourly', label: 'Hourly' },
  { id: 'daily', label: 'Daily' },
  { id: 'weekdays', label: 'Weekdays' },
  { id: 'weekly', label: 'Weekly' },
  { id: 'monthly', label: 'Monthly' },
]

export const WEEKDAYS = [
  'Sunday',
  'Monday',
  'Tuesday',
  'Wednesday',
  'Thursday',
  'Friday',
  'Saturday',
]

export const DEFAULT_SCHEDULE: Schedule = {
  frequency: 'daily',
  time: '07:30',
  weekday: 1,
  day: 1,
}

function parts(time: string): [number, number] {
  const [h, m] = time.split(':')
  const hour = Number(h)
  const minute = Number(m)
  return [Number.isFinite(hour) ? hour : 0, Number.isFinite(minute) ? minute : 0]
}

function pad(value: number): string {
  return value < 10 ? '0' + value : String(value)
}

export function clockFor(time: string): string {
  const [hour, minute] = parts(time)
  const suffix = hour < 12 ? 'AM' : 'PM'
  const twelve = hour % 12 === 0 ? 12 : hour % 12
  return twelve + ':' + pad(minute) + ' ' + suffix
}

export function formatWhen(date: Date, now: Date): string {
  const clock = clockFor(pad(date.getUTCHours()) + ':' + pad(date.getUTCMinutes())) + ' UTC'
  const day = (held: Date) => held.toISOString().slice(0, 10)
  const tomorrow = new Date(now.getTime() + 86400000)

  if (day(date) === day(now)) return 'Today at ' + clock
  if (day(date) === day(tomorrow)) return 'Tomorrow at ' + clock

  const month = date.toLocaleDateString('en-US', { month: 'short', timeZone: 'UTC' })
  return WEEKDAYS[date.getUTCDay()].slice(0, 3) + ' ' + month + ' ' + date.getUTCDate() + ' at ' + clock
}

export function formatWhenIn(date: Date, now: Date, zone: string | undefined): string {
  const read = zone === undefined ? '' : zoneTheBrowserReads(zone)
  if (read.length === 0 || read === 'UTC') return formatWhen(date, now)
  const parts = (at: Date) => {
    const held = new Intl.DateTimeFormat('en-US', { timeZone: read, year: 'numeric', month: 'short', day: 'numeric', weekday: 'short', hour: 'numeric', minute: '2-digit', hourCycle: 'h12' }).formatToParts(at)
    const part = (kind: string) => held.find((one) => one.type === kind)?.value ?? ''
    return { day: `${part('year')}-${part('month')}-${part('day')}`, weekday: part('weekday'), month: part('month'), date: part('day'), clock: `${part('hour')}:${part('minute')} ${part('dayPeriod')}` }
  }
  let shown: ReturnType<typeof parts>
  try {
    shown = parts(date)
  } catch {
    return formatWhen(date, now)
  }
  const clock = shown.clock + ' ' + zone
  if (shown.day === parts(now).day) return 'Today at ' + clock
  if (shown.day === parts(new Date(now.getTime() + 86400000)).day) return 'Tomorrow at ' + clock
  return shown.weekday + ' ' + shown.month + ' ' + shown.date + ' at ' + clock
}

export function untilText(date: Date, now: Date): string {
  const mins = Math.max(0, Math.round((date.getTime() - now.getTime()) / 60000))
  if (mins < 60) return 'in ' + mins + ' min'
  const hours = Math.round(mins / 60)
  if (hours < 48) return 'in ' + hours + ' h'
  return 'in ' + plural(Math.round(hours / 24), 'day')
}

function field(raw: string, low: number, high: number): number | null {
  if (!/^\d+$/.test(raw)) return null
  const value = Number(raw)
  return value >= low && value <= high ? value : null
}

export function scheduleFromCron(cron: string): Schedule | null {
  const fields = cron.trim().split(/\s+/)
  if (fields.length !== 5) return null
  const [minuteRaw, hourRaw, dayRaw, monthRaw, weekdayRaw] = fields
  const minute = field(minuteRaw, 0, 59)
  if (minute === null || monthRaw !== '*') return null
  if (hourRaw === '*') {
    if (dayRaw !== '*' || weekdayRaw !== '*') return null
    return { ...DEFAULT_SCHEDULE, frequency: 'hourly', time: '00:' + pad(minute) }
  }
  const hour = field(hourRaw, 0, 23)
  if (hour === null) return null
  const time = pad(hour) + ':' + pad(minute)
  if (dayRaw === '*' && weekdayRaw === '*') {
    return { ...DEFAULT_SCHEDULE, frequency: 'daily', time }
  }
  if (dayRaw === '*' && weekdayRaw === '1-5') {
    return { ...DEFAULT_SCHEDULE, frequency: 'weekdays', time }
  }
  if (dayRaw === '*') {
    const weekday = field(weekdayRaw, 0, 6)
    return weekday === null ? null : { ...DEFAULT_SCHEDULE, frequency: 'weekly', time, weekday }
  }
  if (weekdayRaw === '*') {
    const day = field(dayRaw, 1, 31)
    return day === null ? null : { ...DEFAULT_SCHEDULE, frequency: 'monthly', time, day }
  }
  return null
}

let operatorZone = ''

export function setOperatorZone(zone: string): void {
  operatorZone = zone
}

export function operatorZoneIsSet(): boolean {
  return operatorZone.length > 0
}

export function browserZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone ?? ''
  } catch {
    return ''
  }
}

export function zoneTheBrowserReads(name: string): string {
  const offset = /^UTC([+-])(\d{2}):(\d{2})$/.exec(name.trim())
  const spelled = offset === null ? name.trim() : offset[3] === '00' ? (Number(offset[2]) === 0 ? 'UTC' : `Etc/GMT${offset[1] === '+' ? '-' : '+'}${Number(offset[2])}`) : `${offset[1]}${offset[2]}:${offset[3]}`
  if (spelled.length === 0) return ''
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: spelled })
    return spelled
  } catch {
    return ''
  }
}

export function calendarZone(): string {
  return operatorZone.length > 0 ? operatorZone : browserZone()
}

export const BROWSER_ZONE_SAID = "No time zone is set in Settings, General, so the calendar uses this browser's zone."

export function machineZoneSaid(zone: string): string {
  return `No time zone is set in Settings, General, so the calendar uses the zone Resolute is using, ${zone}.`
}

export type WallClock = { date: string; time: string; year: number; month: number; day: number; hour: number; minute: number; weekday: number }

const WEEKDAY_NUMBER: Record<string, number> = { Sun: 0, Mon: 1, Tue: 2, Wed: 3, Thu: 4, Fri: 5, Sat: 6 }

function two(n: number): string {
  return n < 10 ? '0' + n : String(n)
}

export function wallClockAt(epochSecs: number, zone: string = calendarZone()): WallClock {
  const options: Intl.DateTimeFormatOptions = { year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', weekday: 'short', hourCycle: 'h23' }
  let parts: Intl.DateTimeFormatPart[]
  try {
    parts = new Intl.DateTimeFormat('en-US', zone.length > 0 ? { ...options, timeZone: zone } : options).formatToParts(new Date(epochSecs * 1000))
  } catch {
    parts = new Intl.DateTimeFormat('en-US', options).formatToParts(new Date(epochSecs * 1000))
  }
  const part = (type: string) => parts.find((one) => one.type === type)?.value ?? ''
  const year = Number(part('year'))
  const month = Number(part('month'))
  const day = Number(part('day'))
  const hour = Number(part('hour')) % 24
  const minute = Number(part('minute'))
  return { date: year + '-' + two(month) + '-' + two(day), time: two(hour) + ':' + two(minute), year, month, day, hour, minute, weekday: WEEKDAY_NUMBER[part('weekday')] ?? 0 }
}

function asIfUtc(clock: WallClock): number {
  return Date.UTC(clock.year, clock.month - 1, clock.day, clock.hour, clock.minute) / 1000
}

export function epochIn(date: string, time: string, zone: string = calendarZone()): number {
  const [year, month, day] = date.split('-').map(Number)
  const [hour, minute] = (time.length > 0 ? time : '00:00').split(':').map(Number)
  const wanted = Date.UTC(year, (month ?? 1) - 1, day ?? 1, hour || 0, minute || 0) / 1000
  let guess = wanted - (asIfUtc(wallClockAt(wanted, zone)) - wanted)
  const off = asIfUtc(wallClockAt(guess, zone)) - guess
  guess = wanted - off
  return guess
}

export function wallClockExists(date: string, time: string, zone: string = calendarZone()): boolean {
  const at = wallClockAt(epochIn(date, time, zone), zone)
  return at.date === date && at.time === time
}

export function zoneAt(at: Date, zone: string = calendarZone()): string {
  try {
    const options: Intl.DateTimeFormatOptions = { timeZoneName: 'short' }
    const named = new Intl.DateTimeFormat('en-US', zone.length > 0 ? { ...options, timeZone: zone } : options)
      .formatToParts(at)
      .find((part) => part.type === 'timeZoneName')?.value
    return named !== undefined && named.length > 0 ? named : "this device's time"
  } catch {
    return "this device's time"
  }
}

export function zoneOn(date: string, time: string, zone: string = calendarZone()): string {
  const at = /^\d{4}-\d{2}-\d{2}$/.test(date) ? new Date(epochIn(date, time, zone) * 1000) : new Date()
  return zoneAt(Number.isNaN(at.getTime()) ? new Date() : at, zone)
}

export function writtenBySaid(madeBy: string | null | undefined): string | null {
  return typeof madeBy === 'string' && madeBy.length > 0 ? `Written by session ${markedHidden(madeBy)}, not by you` : null
}
