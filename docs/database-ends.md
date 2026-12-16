# SQL Server data and log file boundaries

The probe reads slot zero of the 8 KiB file header page. Older copies of
this record can remain in free space and can contain earlier lengths. It
checks the variable column directory, binding identifier, file and group
numbers, and takes the page count from variable field five. Each SQL page
used for metadata must pass its checksum or torn-page sector check. The
latter restores the low bits of sector ends before interpreting slots.

* For a primary MDF, the probe checks boot page 9 and looks for the
  sysprufiles clustered leaf (object 24) within the first 512 pages.
  Its first live record must identify the primary data file and repeat
  the page count. Only the 248-byte fixed portion layout is supported.
* For an LDF with file ID 2, version 5 virtual log file headers must
  describe consecutive ranges starting after page zero. The probe checks
  every start and length up to 4,096 segments and requires the final
  segment to end at the declared file size.

Other layouts retain the estimate. These checks do not validate user
tables, replay transactions, or establish that a database can be attached.
A database space allocation map alone is insufficient. For example, some
ESE databases contain preallocated pages beyond the last owned extent.

## Sample checks

The lengths below were checked directly against files distributed in
these NuGet packages. The unit tests use synthetic records.

| Package | MDF bytes | LDF bytes |
| --- | ---: | ---: |
| Northwind.Db 1.0.0 | 3,538,944 | |
| northwind.ef.codefirst 4.6.1.2 | 5,111,808 | |
| Altairis.Samples.Data.Northwind.Linq2Sql 1.0.1 | 4,259,840 | 1,064,960 |
| Tmsnet.Northwind 1.0.5 | 8,388,608 | |
