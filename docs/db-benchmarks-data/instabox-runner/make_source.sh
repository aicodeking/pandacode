#!/bin/bash
# make_source.sh: the 0.3.164-shaped first-open source fo/big.db and its source.txt
set -e; R=${R19_ROOT:?}; FO=$R/fo; mkdir -p $FO
rm -f $FO/big.db*; cp $R/rb/fixture0164.db $FO/big.db
python3 -I $R/scripts/double.py $FO/big.db
(cd $FO && R9_DB=$FO/big.db R9_MODE=open $R/bins/probe_0164 r9_probe::r9_probe --ignored --exact --nocapture --test-threads=1) > $R/logs/source_open_0164.txt 2>&1
grep -q "R9 OPEN_OK" $R/logs/source_open_0164.txt
python3 -I -c 'import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute("PRAGMA wal_checkpoint(TRUNCATE)"); c.close()' $FO/big.db
rm -f $FO/big.db-wal $FO/big.db-shm
mib=$(python3 -I -c 'import os,sys; print(f"{os.path.getsize(sys.argv[1])/1048576:.1f}")' $FO/big.db)
{ echo "SOURCE_MIB=$mib"; echo "SOURCE=benchmark fixture exported by v0.3.164 (probe_0164: its schema, flag-6 tracker triggers and goal index), every message row duplicated, one BLOB and one text running tool row added, VACUUMed, then opened once by v0.3.164 (probe_0164)"
  grep '^R9 ' $R/logs/source_open_0164.txt | grep -v '^R9 mode=\|^R9 OPEN_'; } > $R/out-source.txt
