-- Retention sums `estimated_bytes` per partition after every insert batch. The
-- column is stored behind `feedback_log_body`, so reading it from the table
-- walks each row's overflow chain. Carry it in the partition indexes instead.
-- The partial index also carries `thread_id` so its own filter needs no row.
DROP INDEX idx_logs_thread_id_ts;
DROP INDEX idx_logs_process_uuid_threadless_ts;

CREATE INDEX idx_logs_thread_id_ts
    ON logs(thread_id, ts DESC, ts_nanos DESC, id DESC, estimated_bytes);
CREATE INDEX idx_logs_process_uuid_threadless_ts
    ON logs(process_uuid, ts DESC, ts_nanos DESC, id DESC, estimated_bytes, thread_id)
    WHERE thread_id IS NULL;
