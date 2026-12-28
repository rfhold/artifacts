# Reminders and recurrence

For a repeat reminder, open the task at `/todos/{id}` in the paired app.
Choose **Remind me**, select a time and choose the repeat interval.
Check the local dates before approval. Daily and weekly reminders follow the selected local time.
The scheduler skips nonexistent times and uses the first occurrence of a repeated time.
Task completion stops future reminders.

For a new occurrence of a task, keep the completed record.
Use **Next occurrence** on that record or call `create_task` with a fresh key.
Each occurrence has its own ID. Set a personal reminder on the new task if requested.

The task tools do not enroll devices. Each person approves reminders and enables alerts on each device separately.
A timer can run without browser permission. The device then receives no push alert.
The delivery history shows provider status. It cannot prove a person saw a notification.
