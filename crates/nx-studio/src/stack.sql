-- Deduplicate RAW + JPEG pairs before comparing shutter times. Prefer JPEG
-- metadata when the RAW decoder cannot read the camera's EXIF block.
WITH ranked AS (
    SELECT sidecar, folder_id, camera, coalesce(json_extract(exif,'$.serial'),'') serial,
           unixepoch(shot_at) stamp,
           row_number() OVER (PARTITION BY sidecar ORDER BY (format='JPEG') DESC, path) rank
    FROM file
    WHERE (?1 IS NULL OR folder_id=?1) AND format IN ('JPEG','RAW','HEIF','TIFF')
      AND length(trim(camera))>0 AND unixepoch(shot_at) IS NOT NULL
), gaps AS (
    SELECT *, stamp-lag(stamp) OVER (
        PARTITION BY folder_id,camera,serial ORDER BY stamp,sidecar
    ) AS gap FROM ranked WHERE rank=1
), numbered AS (
    SELECT *, sum(gap IS NULL OR gap>1) OVER (
        PARTITION BY folder_id,camera,serial ORDER BY stamp,sidecar
    ) AS burst FROM gaps
), assigned AS (
    SELECT sidecar, count(*) OVER seq AS members,
           first_value(sidecar) OVER (
               seq ORDER BY (sidecar IN (SELECT sidecar FROM chosen_cover)) DESC, stamp, sidecar
           ) AS cover
    FROM numbered WINDOW seq AS (PARTITION BY folder_id,camera,serial,burst)
)
INSERT INTO stack(sidecar,cover,members)
SELECT sidecar,cover,members FROM assigned WHERE members>=2;
