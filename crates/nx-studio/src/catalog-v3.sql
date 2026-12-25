-- Account for only committed previews. Both the foreground and the thumbnail
-- worker can replace an entry, so keep the byte count in the same transaction.
CREATE INDEX cache_recency ON cache(used,key);
CREATE INDEX cache_key ON cache(key);
INSERT INTO option(name,value) SELECT 'cache_bytes',coalesce(sum(bytes),0) FROM cache;
CREATE TRIGGER cache_add AFTER INSERT ON cache BEGIN
  UPDATE option SET value=value+NEW.bytes WHERE name='cache_bytes';
END;
CREATE TRIGGER cache_remove AFTER DELETE ON cache BEGIN
  UPDATE option SET value=value-OLD.bytes WHERE name='cache_bytes';
END;
CREATE TRIGGER cache_resize AFTER UPDATE OF bytes ON cache BEGIN
  UPDATE option SET value=value+NEW.bytes-OLD.bytes WHERE name='cache_bytes';
END;
PRAGMA user_version=3;
