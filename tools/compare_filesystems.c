/* Fixture setup for compare_filesystems.py. ntfscp cannot mkdir or unlink.
 * Run only in the disposable directory created by the Python driver. */
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <ntfs-3g/volume.h>
#include <ntfs-3g/dir.h>
#include <ntfs-3g/unistr.h>

static void fail(const char *op)
{
    perror(op);
    exit(EXIT_FAILURE);
}

static void change_root(ntfs_volume *volume, const char *name, int create)
{
    ntfschar *utf16 = NULL;
    int len = ntfs_mbstoucs(name, &utf16);
    if (len <= 0 || len > 255)
        fail("ntfs_mbstoucs");
    ntfs_inode *root = ntfs_inode_open(volume, FILE_root);
    if (!root)
        fail("ntfs_inode_open");
    if (create) {
        ntfs_inode *dir = ntfs_create(root, 0, utf16, len, S_IFDIR);
        if (!dir || ntfs_inode_close(dir) || ntfs_inode_close(root))
            fail("create directory");
    } else {
        ntfs_inode *file = ntfs_pathname_to_inode(volume, NULL, name);
        /* ntfs_delete closes both inodes. */
        if (!file || ntfs_delete(volume, name, file, root, utf16, len))
            fail("delete fixture");
    }
    free(utf16);
}

int main(int argc, char **argv)
{
    struct stat info;
    if (argc != 2 || (strcmp(argv[1], "mkdir") && strcmp(argv[1], "unlink")) ||
        lstat("volume.img", &info) || !S_ISREG(info.st_mode) || info.st_nlink != 1)
        return EXIT_FAILURE;
    ntfs_volume *volume = ntfs_mount("volume.img", 0);
    if (!volume)
        fail("ntfs_mount");
    if (!strcmp(argv[1], "mkdir"))
        change_root(volume, "DIR", 1);
    else {
        change_root(volume, "GONE.TXT", 0);
        change_root(volume, "DELETED.BIN", 0);
    }
    if (ntfs_umount(volume, 0))
        fail("ntfs_umount");
    return EXIT_SUCCESS;
}
