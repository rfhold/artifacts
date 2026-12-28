# Reminders and recurrence

A person sets a timer in Todo by sliding a task's dots, by dropping the task on the dial or the tape, or in the add field.
The field reads `stretch in 20m`, `call at 3:30`, `call tomorrow at 8am`, `water plants daily` and `bins every monday at 7pm`.
Timers save at once. Undo or a slide back to zero turns one off.

Each task has one personal reminder. Daily and weekly reminders follow the local time and stop when the task is complete.
A new time on a repeating task makes it a one-time reminder.
The scheduler skips nonexistent times and uses the first occurrence of a repeated time.

For a new occurrence of a finished task, keep the completed record and call `create_task` with a fresh key.
Each occurrence has its own ID. Set a personal reminder on the new task if requested.

A notification shows the task title and opens `/todos/{id}`.
It reaches every device where the person has allowed notifications for Todo.
A timer can run without browser permission. That device then stays silent.
