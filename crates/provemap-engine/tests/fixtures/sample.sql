CREATE TABLE dbo.Users (Id int NOT NULL PRIMARY KEY, Name nvarchar(100) NOT NULL);
GO
CREATE PROCEDURE dbo.FindUser @Name nvarchar(100)
AS
BEGIN
    SELECT Id FROM dbo.Users WHERE Name = @Name;
    EXEC('SELECT Name FROM dbo.Users WHERE Name = N''김''');
END;
GO
