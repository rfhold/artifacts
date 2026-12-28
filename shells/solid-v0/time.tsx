import { DurationDial as Duration } from '@artifacts/dot/time'
import { adapt } from './component'

export { duration, countdown, zoned, recurrencePreview } from '@artifacts/dot/time'
export const DurationDial = adapt(Duration)
