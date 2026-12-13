use file_id::{FileId, get_file_id};
use rusqlite::{Connection, Result};
use std::path::Path;
use std::time::Instant;
use std::time::UNIX_EPOCH;
use walkdir::{DirEntry, WalkDir};

fn get_identity(path: &Path) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let (volume, id) = match get_file_id(path)? {
        FileId::Inode {
            device_id,
            inode_number,
        } => (device_id, inode_number as u128),
        FileId::LowRes {
            volume_serial_number,
            file_index,
        } => (volume_serial_number as u64, file_index as u128),
        FileId::HighRes {
            volume_serial_number,
            file_id,
        } => (volume_serial_number as u64, file_id as u128),
    };

    Ok((volume.to_be_bytes().to_vec(), id.to_be_bytes().to_vec()))
}

fn init_db(name: &str) -> Result<Connection, Box<dyn std::error::Error>> {
    // Database
    let conn = match Connection::open(name) {
        Ok(conn) => {
            println!("Succesfully created sqlite database named virtual_dir.db!");
            conn
        }
        Err(err) => {
            eprintln!("Failed to connect to database: {}", err);
            return Err(err.into());
        }
    };

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS paths (
            id INTEGER PRIMARY KEY,
            path TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            size INTEGER,
            is_dir INTEGER NOT NULL,
            modified_at INTEGER,
            extension TEXT,
            volume_id BLOB,
            file_id BLOB
        );

        CREATE INDEX IF NOT EXISTS idx_file_identity
        ON paths (volume_id, file_id);",
    )?;

    Ok(conn)
}

fn walk<E: std::fmt::Display>(
    path: &str,
    mut callback: impl FnMut(&DirEntry) -> Result<(), E>,
) -> Result<i32, E> {
    let mut total_skip_count = 0;

    // Symbolic links are excluded
    for result in WalkDir::new(path).follow_links(false) {
        match result {
            Ok(entry) => {
                if let Err(err) = callback(&entry) {
                    eprintln!("[Callback] Error in {}: {}", entry.path().display(), err);
                }
            }
            Err(err) => {
                total_skip_count += 1;
                eprintln!("[Traversal] Error: {}", err);
            }
        }
    }

    Ok(total_skip_count)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const DB_NAME: &str = "virtual_dir.db";
    const PATH: &str = "G:\\";

    // 1. Create and init database ("virtual_dir.db"), and its connection, transaction, and prepared statement
    println!("Connecting to database...");
    let mut conn: Connection = init_db(DB_NAME)?;
    println!("Connected to database...");

    println!("Initializing transactions...");
    let tx = conn.transaction()?;

    // Delete all data before re-initializing
    // tx.execute("DELETE FROM paths", [])?;

    // 2. Prepare transaction statement for parsing the statement just once and preventing overheads
    // Local scope so that it automatically releases resources associated with compiled SQL statement and the stmt to remove its reference to tx afterwards

    let walk_start_time;
    let walk_end_time;
    let mut total_folder_count = 0;
    let mut total_file_count = 0;
    let total_skip_count;

    println!("Initializing prepared statements...");

    {
        let mut stmt = tx.prepare(
            "INSERT INTO paths (path, name, size, is_dir, modified_at, extension, volume_id, file_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;

        println!("Scanning the whole file system of {}...", PATH);

        // 3. Scan whole directory with walk
        walk_start_time = Instant::now();
        total_skip_count = walk(PATH, |entry| -> rusqlite::Result<()> {
            let dirpath = entry.path();
            let name = entry.file_name();
            let is_dir = entry.file_type().is_dir();

            let metadata = entry.metadata().ok();

            let size = metadata
                .as_ref()
                .filter(|_| entry.file_type().is_file())
                .and_then(|m| i64::try_from(m.len()).ok());

            let modified_at = metadata
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_secs()).ok());

            let extension = dirpath
                .extension()
                .filter(|_| entry.file_type().is_file())
                .map(|ext| ext.to_string_lossy());

            let (volume_id, file_id) = get_identity(entry.path())?;

            stmt.execute(rusqlite::params![
                dirpath.to_string_lossy().as_ref(),
                name.to_string_lossy().as_ref(),
                size,
                is_dir,
                modified_at,
                extension,
                volume_id,
                file_id
            ])?;

            if is_dir {
                total_folder_count += 1;
            } else {
                total_file_count += 1;
            }

            Ok(())
        })?;
        walk_end_time = Instant::now();
    }

    // 4. Create and commit a database transaction to store all inserts per iteration
    tx.commit()?;

    println!(
        "Scanned completed. Elapsed time is {:.2}s with a total of {} files, {} folders, and {} skips due to errors!",
        (walk_end_time - walk_start_time).as_secs_f64(),
        total_file_count,
        total_folder_count,
        total_skip_count
    );

    Ok(())
}
