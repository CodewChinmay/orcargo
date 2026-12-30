//! The database as bytes: taken while other programs use it, and looked at before it is put back.

use std::path::Path;

use rusqlite::Connection;
use zeroize::Zeroizing;

use super::vault::{self, Kept};
use super::{database, schema, Store, StoreError, VaultError};

/// The bytes 18 and 19 of the file say that a log lies beside it. A copy has none.
const LOG_MARK: std::ops::Range<usize> = 18..20;
const NO_LOG: [u8; 2] = [1, 1];

/// What a backup takes from the store.
pub(crate) struct Taken {
    /// The database, whole and of one moment.
    pub(crate) database: Zeroizing<Vec<u8>>,
    /// The key of the stored secrets, when it is a file.
    pub(crate) key: Option<Zeroizing<Vec<u8>>>,
}

impl Store {
    /// The database of this moment, with what is only in its log yet, and the key that opens it.
    ///
    /// # Errors
    /// When the database is damaged, or its key is gone or another one: such a backup would be worth nothing.
    pub(crate) fn take(&mut self) -> Result<Taken, VaultError> {
        let bytes = self.bytes().map_err(database(&self.path))?;
        let key = match vault::kept(&self.connection, &self.path)? {
            Some(Kept::File) => Some(vault::key_bytes(&self.folder)?),
            Some(Kept::Passphrase) | None => None,
        };
        Ok(Taken {
            database: bytes,
            key,
        })
    }

    fn bytes(&mut self) -> rusqlite::Result<Zeroizing<Vec<u8>>> {
        // The first question fixes the moment; what others write after it is not seen.
        self.connection
            .execute_batch("BEGIN; SELECT count(*) FROM stacks;")?;
        let bytes = self
            .connection
            .serialize("main")
            .map(|data| Zeroizing::new(data.to_vec()));
        self.connection.execute_batch("ROLLBACK")?;
        let mut bytes = bytes?;
        if let Some(mark) = bytes.get_mut(LOG_MARK) {
            mark.copy_from_slice(&NO_LOG);
        }
        Ok(bytes)
    }
}

/// A stack in the list of a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) folder: String,
    /// Whether Orcargo made it, so its files are in the data folder.
    pub(crate) managed: bool,
}

/// A copy that was looked at, in memory.
pub(crate) struct Copy {
    connection: Connection,
    /// How many people have an account.
    pub(crate) people: u32,
    /// The list of stacks.
    pub(crate) stacks: Vec<Listed>,
    /// Whether the stored secrets need the passphrase in `ORCARGO_SECRET`.
    pub(crate) passphrase: bool,
}

impl Copy {
    /// Looks whether the bytes are a database that this program can use, and that the key opens. `path` is
    /// what a message names.
    ///
    /// # Errors
    /// What is wrong with it.
    pub(crate) fn of(bytes: &[u8], key: Option<&[u8]>, path: &Path) -> Result<Self, VaultError> {
        let at = || database(path);
        let mut connection = Connection::open_in_memory().map_err(at())?;
        connection
            .deserialize_read_exact("main", bytes, bytes.len(), false)
            .map_err(at())?;
        let found: String = connection
            .pragma_query_value(None, "quick_check", |row| row.get(0))
            .map_err(at())?;
        if found != "ok" {
            return Err(StoreError::Damaged(path.to_owned()).into());
        }
        schema::migrate(&mut connection, path, schema::STEPS)?;
        let kept = vault::kept(&connection, path)?;
        if matches!(kept, Some(Kept::File)) {
            vault::check_key(&connection, key, path)?;
        }
        let people = connection
            .query_row("SELECT count(*) FROM people", [], |row| row.get(0))
            .map_err(at())?;
        let stacks = super::stacks::all(&connection)
            .map_err(at())?
            .into_iter()
            .map(|entry| Listed {
                folder: entry.folder.to_string_lossy().into_owned(),
                managed: entry.managed,
            })
            .collect();
        Ok(Self {
            connection,
            people,
            stacks,
            passphrase: matches!(kept, Some(Kept::Passphrase)),
        })
    }

    /// The bytes to put back. Nobody is signed in with them and no link works, as somebody may have been shut
    /// out after the copy was made.
    ///
    /// # Errors
    /// When the database refuses.
    pub(crate) fn signed_out(mut self, path: &Path) -> Result<Zeroizing<Vec<u8>>, StoreError> {
        self.connection
            .execute_batch("DELETE FROM sessions; DELETE FROM links;")
            .map_err(database(path))?;
        let bytes = self
            .connection
            .serialize("main")
            .map_err(database(path))?
            .to_vec();
        Ok(Zeroizing::new(bytes))
    }
}
